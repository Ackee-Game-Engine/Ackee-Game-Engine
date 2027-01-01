//! ABI 1.65 engine functions (ADR 0166): a network of roads from one file.
//!
//! A network is an entity. Its lanes are laid the moment it is there, and its lines answered to a
//! map, wherever anyone is. Its roads and junctions ([`crate::api_roads`]) are built as the
//! streaming sources come within its reach and go as they leave it, so a network may cover a
//! country. Everything is measured from each road's own first node, in absolute metres, so the last
//! town of it is as exact as the first.

use ackee_abi_core::SliceOut;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
use ackee_scene::road_network::{RoadNetworkDesc, RoadNetworkPlace, RoadStyleDesc};
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;
use ackee_terrain::road::{self, RoadEnd, RoadPoint, RoadShape, SectionPoint};
use ackee_traffic::{LaneGraph, LaneId};

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::api_meshes::meshes;
use crate::api_roads;
use crate::api_traffic;
use crate::api_tunnels::made_from;
use crate::{from_abi_entity, to_abi_entity};

/// Past its reach by this much a road is taken down again.
const HYSTERESIS: f32 = 1.2;
/// The roads and junctions built in one step while a network streams in.
const BUILT_A_STEP: usize = 4;
/// Within this share of its reach a road is built whatever else was.
const AT_ONCE: f32 = 0.5;

/// A network's measures: the query term `"RoadNetwork"` ([`AckeeRoadNetworkData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RoadNetworkData {
    pub reach: f32,
    pub length: f32,
    pub roads: u32,
    pub junctions: u32,
    pub lanes: u32,
    pub built: u32,
}

impl Component for RoadNetworkData {}

const _: () = {
    assert!(size_of::<RoadNetworkData>() == size_of::<AckeeRoadNetworkData>());
    assert!(
        std::mem::offset_of!(RoadNetworkData, built)
            == std::mem::offset_of!(AckeeRoadNetworkData, built)
    );
};

/// A rectangle of ground, from an anchor.
#[derive(Debug, Clone, Copy)]
struct Footprint {
    low: Vec3,
    high: Vec3,
}

impl Footprint {
    fn of(points: &[Vec3], margin: f32) -> Self {
        let (low, high) = points.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(low, high), p| (low.min(*p), high.max(*p)),
        );
        Self {
            low: low - Vec3::splat(margin),
            high: high + Vec3::splat(margin),
        }
    }

    /// Metres on the ground from a point to it.
    fn distance(&self, p: Vec3) -> f32 {
        let away = (self.low - p).max(p - self.high).max(Vec3::ZERO);
        away.x.hypot(away.z)
    }
}

/// A road or a junction, built or not.
#[derive(Debug)]
struct Piece {
    /// What its numbers are measured from, absolute.
    anchor: [f64; 3],
    footprint: Footprint,
    style: usize,
    built: Option<Entity>,
    levelled: bool,
    /// It cannot be built, and was logged.
    failed: bool,
}

#[derive(Debug)]
struct NetworkRoad {
    id: u32,
    from: u32,
    to: u32,
    points: Vec<RoadPoint>,
    line: Vec<Vec3>,
    length: f32,
    width: f32,
    lanes: Vec<LaneId>,
    piece: Piece,
}

#[derive(Debug)]
struct NetworkNode {
    id: u32,
    radius: f32,
    roads: u32,
    /// The ends of the roads that meet in it; none where only one comes.
    ends: Vec<RoadEnd>,
    piece: Piece,
}

#[derive(Debug)]
struct Style {
    desc: RoadStyleDesc,
    shape: RoadShape,
    /// The materials made for it, by slot, with its first road; 0 for the engine's own.
    materials: Option<Vec<u32>>,
}

#[derive(Debug)]
struct Network {
    /// None until the entity of the scene it was laid for is there.
    entity: Option<Entity>,
    place: RoadNetworkPlace,
    /// A scene's entity has it, and not one the game made.
    authored: bool,
    styles: Vec<Style>,
    roads: Vec<NetworkRoad>,
    nodes: Vec<NetworkNode>,
    /// Its first lane's id, and how many ids from there are its.
    first_lane: LaneId,
    lanes: u32,
    /// Whether what is near has been built once: from then on it is built a little at a time.
    begun: bool,
}

/// The world's networks of roads (a resource, made with the first).
#[derive(Debug, Default)]
pub struct RoadNetworks {
    all: Vec<Network>,
}

fn apart(a: [f64; 3], b: [f64; 3]) -> Vec3 {
    Vec3::new(
        (a[0] - b[0]) as f32,
        (a[1] - b[1]) as f32,
        (a[2] - b[2]) as f32,
    )
}

fn shape_of(desc: &RoadStyleDesc) -> RoadShape {
    RoadShape {
        section: (desc.section.iter())
            .map(|&(offset, height, slot)| SectionPoint {
                offset,
                height,
                slot,
            })
            .collect(),
        structure: desc.structure,
        deck: desc.deck,
        bridge_above: desc.bridge_above,
        buried_below: desc.buried_below,
        support_spacing: match desc.support_spacing > 0.0 {
            true => desc.support_spacing.max(desc.support_width).max(0.5),
            false => 0.0,
        },
        support_width: desc.support_width,
    }
}

/// Metres along a line to each of its points.
fn measured(line: &[Vec3]) -> Vec<f32> {
    let mut along = vec![0.0; line.len()];
    for i in 1..line.len() {
        along[i] = along[i - 1] + line[i].distance(line[i - 1]);
    }
    along
}

/// A road's points without the first `start` and the last `end` metres of it.
fn cut(points: &[RoadPoint], start: f32, end: f32) -> Vec<RoadPoint> {
    let line = road::line(points, 0.0, 0.0);
    let along = measured(&line);
    let Some(&length) = along.last() else {
        return points.to_vec();
    };
    let (start, end) = (start.min(length * 0.45), end.min(length * 0.45));
    // Where along the line each point is.
    let mut from = 0;
    let places: Vec<f32> = (points.iter())
        .map(|p| {
            let near = |i: &usize| line[*i].distance_squared(p.position);
            from = (from..line.len())
                .min_by(|a, b| near(a).total_cmp(&near(b)))
                .unwrap_or(from);
            along[from]
        })
        .collect();
    let at = |distance: f32| {
        let i = (along.partition_point(|a| *a < distance)).clamp(1, line.len() - 1);
        let step = (along[i] - along[i - 1]).max(1e-6);
        let position =
            line[i - 1].lerp(line[i], ((distance - along[i - 1]) / step).clamp(0.0, 1.0));
        let j = (places.partition_point(|a| *a < distance)).clamp(1, places.len() - 1);
        let step = (places[j] - places[j - 1]).max(1e-6);
        let share = ((distance - places[j - 1]) / step).clamp(0.0, 1.0);
        RoadPoint {
            position,
            bank: points[j - 1].bank + (points[j].bank - points[j - 1].bank) * share,
        }
    };
    let (first, last) = (start, length - end);
    let inner = (points.iter().zip(&places))
        .filter(|(_, a)| **a > first + 1.0 && **a < last - 1.0)
        .map(|(p, _)| *p);
    std::iter::once(match start > 0.0 {
        true => at(first),
        false => points[0],
    })
    .chain(inner)
    .chain(std::iter::once(match end > 0.0 {
        true => at(last),
        false => points[points.len() - 1],
    }))
    .collect()
}

/// How far from a node its roads must stop so that none runs into another: each with its way out of
/// the node and half its width.
fn room(arms: &[(Vec3, f32)]) -> f32 {
    let mut most = 0.0f32;
    for (i, (a, wide)) in arms.iter().enumerate() {
        for (b, other) in &arms[i + 1..] {
            let cos = (a.x * b.x + a.z * b.z).clamp(-1.0, 1.0);
            let sin = libm::sqrtf(1.0 - cos * cos);
            // Two that go on into one another need none, and two that leave side by side need more
            // than there is: `cut` stops at what the road has.
            if sin > 0.1 || cos > 0.0 {
                let sin = sin.max(0.02);
                most = most.max((other + wide * cos) / sin);
                most = most.max((wide + other * cos) / sin);
            }
        }
    }
    most + if arms.len() > 2 { 2.0 } else { 1.0 }
}

/// Works a network out: where each road goes once there is room for the junctions, and which ends
/// meet in each.
fn plan(desc: &RoadNetworkDesc, place: &RoadNetworkPlace) -> Result<Network, String> {
    let names: Vec<&String> = desc.styles.keys().collect();
    let styles: Vec<Style> = (desc.styles.values())
        .map(|style| Style {
            shape: shape_of(style),
            desc: style.clone(),
            materials: None,
        })
        .collect();
    let half = |style: usize| {
        let section = &styles[style].shape.section;
        section[0]
            .offset
            .abs()
            .max(section[section.len() - 1].offset.abs())
    };
    let position = |id: u32| {
        let node = desc.nodes.iter().find(|node| node.id == id);
        node.expect("checked as it was read").at
    };
    let index: std::collections::BTreeMap<u32, usize> = (desc.nodes.iter().enumerate())
        .map(|(i, n)| (n.id, i))
        .collect();
    // Each road from node to node, from its first.
    let mut arms: Vec<Vec<(Vec3, f32)>> = vec![Vec::new(); desc.nodes.len()];
    let mut whole = Vec::new();
    for road in &desc.roads {
        let style =
            (names.iter().position(|name| **name == road.style)).expect("checked as it was read");
        let anchor = position(road.from);
        let points: Vec<RoadPoint> = std::iter::once(anchor)
            .chain(road.through.iter().copied())
            .chain(std::iter::once(position(road.to)))
            .enumerate()
            .map(|(i, at)| RoadPoint {
                position: apart(at, anchor),
                bank: road.banks.get(i).copied().unwrap_or(0.0),
            })
            .collect();
        let line = road::line(&points, 0.0, 0.0);
        if line.len() < 2 {
            return Err(format!("road {}: {}", road.id, road::RoadError::Path));
        }
        let level = |v: Vec3| Vec3::new(v.x, 0.0, v.z).normalize_or_zero();
        let (out, back) = (
            level(line[1] - line[0]),
            level(line[line.len() - 2] - line[line.len() - 1]),
        );
        arms[index[&road.from]].push((out, half(style)));
        arms[index[&road.to]].push((back, half(style)));
        whole.push((style, anchor, points));
    }
    let radii: Vec<f32> = (desc.nodes.iter().zip(&arms))
        .map(|(node, arms)| match arms.len() {
            0 | 1 => 0.0,
            _ => node.radius.unwrap_or_else(|| room(arms)),
        })
        .collect();
    let mut nodes: Vec<NetworkNode> = (desc.nodes.iter().zip(&radii))
        .map(|(node, &radius)| NetworkNode {
            id: node.id,
            radius,
            roads: 0,
            ends: Vec::new(),
            piece: Piece {
                anchor: node.at,
                footprint: Footprint {
                    low: Vec3::splat(-radius),
                    high: Vec3::splat(radius),
                },
                style: 0,
                built: None,
                levelled: place.levelled_nodes.contains(&node.id),
                failed: false,
            },
        })
        .collect();
    let mut roads = Vec::new();
    for (road, (style, anchor, points)) in desc.roads.iter().zip(whole) {
        let (a, b) = (index[&road.from], index[&road.to]);
        let points = cut(&points, radii[a], radii[b]);
        let planned = road::plan(&points, &styles[style].shape, |_, _| None)
            .map_err(|error| format!("road {}: {error}", road.id))?;
        for (i, end) in [a, b].into_iter().zip(&planned.ends) {
            let node = &mut nodes[i];
            // A junction is paved as its widest road is.
            if node.roads == 0 || half(style) > half(node.piece.style) {
                node.piece.style = style;
            }
            node.roads += 1;
            node.ends
                .push(api_roads::moved(end, apart(anchor, node.piece.anchor)));
        }
        let line = road::line(&points, 0.0, 0.0);
        roads.push(NetworkRoad {
            id: road.id,
            from: road.from,
            to: road.to,
            piece: Piece {
                anchor,
                footprint: Footprint::of(&line, half(style)),
                style,
                built: None,
                levelled: place.levelled_roads.contains(&road.id),
                failed: false,
            },
            points,
            line,
            length: planned.length,
            width: planned.width,
            lanes: Vec::new(),
        });
    }
    for node in &mut nodes {
        if node.ends.len() < 2 {
            node.ends.clear();
        }
        let surface = styles.get(node.piece.style).map_or(0, |s| s.desc.surface);
        let meets = node.ends.iter().all(|end| end.slots.contains(&surface));
        if !meets {
            return Err(format!(
                "node {}: the roads that meet there do not have the same surface slot",
                node.id
            ));
        }
    }
    Ok(Network {
        entity: None,
        place: place.clone(),
        authored: false,
        styles,
        roads,
        nodes,
        first_lane: 0,
        lanes: 0,
        begun: false,
    })
}

impl Network {
    /// Its lanes in a graph of their own, numbered from 1, each road told its own.
    fn lay_lanes(&mut self, origin: &WorldOrigin) -> LaneGraph {
        let mut graph = LaneGraph::default();
        for road in &mut self.roads {
            let style = &self.styles[road.piece.style];
            let Some(lanes) = &style.desc.lanes else {
                continue;
            };
            let abreast = AckeeRoadLanes {
                struct_size: size_of::<AckeeRoadLanes>() as u32,
                flags: match lanes.keep_left {
                    true => ACKEE_LANES_KEEP_LEFT,
                    false => 0,
                },
                kinds: lanes.kinds,
                forward: lanes.forward,
                backward: lanes.backward,
                width: lanes.width,
                median: lanes.median,
                speed: lanes.speed,
                priority: lanes.priority,
            };
            let at = origin.local(road.piece.anchor);
            let lines = api_traffic::lanes_abreast(&abreast, |offset| {
                (api_roads::surface_line(&road.points, &style.shape, offset).into_iter())
                    .map(|p| p + at)
                    .collect()
            });
            road.lanes = api_traffic::lay_abreast(&mut graph, lines, &abreast);
        }
        // How fast each is left.
        let turning: std::collections::BTreeMap<LaneId, f32> = (self.roads.iter())
            .flat_map(|road| {
                let lanes = self.styles[road.piece.style].desc.lanes.as_ref();
                let speed = lanes.map_or(0.0, |lanes| lanes.turning_speed);
                road.lanes.iter().map(move |lane| (*lane, speed))
            })
            .collect();
        for node in self.nodes.iter().filter(|node| !node.ends.is_empty()) {
            let at = origin.local(node.piece.anchor);
            let mouths: Vec<_> = (node.ends.iter())
                .map(|end| api_roads::mouth(&api_roads::moved(end, at)))
                .collect();
            let near: Vec<LaneId> = (self.roads.iter())
                .filter(|road| road.from == node.id || road.to == node.id)
                .flat_map(|road| road.lanes.iter().copied())
                .collect();
            api_traffic::lay_ways(&mut graph, &near, &mouths, |from| turning[&from]);
        }
        graph
    }
}

/// Puts lanes laid by themselves among the world's, their ids `base` further on.
fn take_in(graph: &mut LaneGraph, laid: &LaneGraph, base: LaneId) {
    graph.reserve(base);
    let (mut ways, mut touching) = (Vec::new(), Vec::new());
    for (id, lane) in laid.lanes() {
        if lane.connector {
            ways.push((id, lane));
            continue;
        }
        graph.add_as(base + id, lane.desc.clone());
        let next = lane.next.iter().copied();
        touching.extend(
            next.filter(|&to| laid.lane(to).is_some_and(|l| !l.connector))
                .map(|to| (id, to)),
        );
    }
    // Connectors keep their numbers, so they come before anything takes the next one free.
    for (id, lane) in ways {
        for (from, to) in lane.before.iter().zip(&lane.next) {
            let (speed, priority) = (lane.desc.speed, lane.desc.priority);
            graph.connect_as(base + id, base + from, base + to, speed, priority);
        }
    }
    for (from, to) in touching {
        graph.connect(base + from, base + to, 1.0, 0);
    }
    for (id, lane) in laid.lanes() {
        for &other in lane.beside.iter().filter(|&&other| other > id) {
            graph.set_beside(base + id, base + other);
        }
    }
}

/// Reads a network and lays its lanes, or finds them where a save laid them, before the entity that
/// has it is there. Whether it could be read.
pub fn prepare_road_network(world: &mut World, place: &RoadNetworkPlace) -> bool {
    let root = world.resource::<ackee_scene::AssetRoot>();
    let path = root.map_or_else(
        || place.file.clone().into(),
        |root| root.0.join(&place.file),
    );
    let read = ackee_vfs::read_to_string(&path)
        .map_err(|error| error.to_string())
        .and_then(|text| RoadNetworkDesc::parse(&text))
        .and_then(|desc| plan(&desc, place));
    let mut network = match read {
        Ok(network) => network,
        Err(error) => {
            ackee_core::log::error!(%error, file = %place.file, "a road network cannot be used");
            return false;
        }
    };
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let laid = network.lay_lanes(&origin);
    if laid.last_id() > 0 {
        let graph = &mut api_traffic::all(world).traffic.graph;
        let base = match place.first_lane {
            0 => graph.last_id(),
            first => first - 1,
        };
        // A save that kept the lanes has them, as the game left them.
        let there = (1..=laid.last_id()).any(|id| graph.lane(base + id).is_some());
        if !there {
            take_in(graph, &laid, base);
        }
        network.first_lane = base + 1;
        network.lanes = laid.last_id();
        for lane in network.roads.iter_mut().flat_map(|road| &mut road.lanes) {
            *lane += base;
        }
    }
    if world.resource::<RoadNetworks>().is_none() {
        world.insert_resource(RoadNetworks::default());
    }
    let all = world.resource_mut::<RoadNetworks>().expect("made above");
    all.all.push(network);
    true
}

/// Gives an entity its network: the one [`prepare_road_network`] read for it, or one read now.
pub fn load_road_network(
    world: &mut World,
    entity: Entity,
    place: &RoadNetworkPlace,
    authored: bool,
) -> bool {
    let waiting = |world: &World| {
        let all = &world.resource::<RoadNetworks>()?.all;
        (all.iter()).position(|n| n.entity.is_none() && n.place == *place)
    };
    if waiting(world).is_none() && !prepare_road_network(world, place) {
        return false;
    }
    let Some(i) = waiting(world) else {
        return false;
    };
    let all = world.resource_mut::<RoadNetworks>().expect("found above");
    let network = &mut all.all[i];
    (network.entity, network.authored) = (Some(entity), authored);
    let data = RoadNetworkData {
        reach: place.reach.max(0.0),
        length: network.roads.iter().map(|road| road.length).sum(),
        roads: network.roads.len() as u32,
        junctions: (network.nodes.iter())
            .filter(|n| !n.ends.is_empty())
            .count() as u32,
        lanes: network.lanes,
        built: 0,
    };
    let ids = network.first_lane..network.first_lane + network.lanes;
    let traffic = api_traffic::all(world);
    for id in ids {
        if traffic.traffic.graph.lane(id).is_some() {
            traffic.owners.insert(id, entity);
        }
    }
    world.insert(entity, data).is_ok()
}

fn kept(network: &Network, reach: f32) -> RoadNetworkPlace {
    RoadNetworkPlace {
        file: network.place.file.clone(),
        reach,
        first_lane: network.first_lane,
        levelled_roads: (network.roads.iter())
            .filter(|road| road.piece.levelled)
            .map(|road| road.id)
            .collect(),
        levelled_nodes: (network.nodes.iter())
            .filter(|node| node.piece.levelled)
            .map(|node| node.id)
            .collect(),
    }
}

/// What a save writes of an entity's network. `edits`: it keeps the changes to the ground.
pub fn save_road_network(world: &World, entity: Entity, edits: bool) -> Option<RoadNetworkPlace> {
    let reach = world.get::<RoadNetworkData>(entity)?.reach;
    let all = &world.resource::<RoadNetworks>()?.all;
    let mut place = kept(all.iter().find(|n| n.entity == Some(entity))?, reach);
    if !edits {
        place.levelled_roads.clear();
        place.levelled_nodes.clear();
    }
    Some(place)
}

/// The networks the game loaded itself, for a save that keeps its changes to the world.
pub fn save_road_networks(world: &World) -> Vec<RoadNetworkPlace> {
    let all = world.resource::<RoadNetworks>().map_or(&[][..], |n| &n.all);
    (all.iter().filter(|network| !network.authored))
        .filter_map(|network| save_road_network(world, network.entity?, true))
        .collect()
}

/// Makes the entity of a network that is not a scene's.
pub fn load_saved_network(world: &mut World, place: &RoadNetworkPlace) -> Option<Entity> {
    let name = ackee_scene::Name("Road network".into());
    let entity = world.spawn_bundle((Transform::default(), name));
    if !load_road_network(world, entity, place, false) {
        world.despawn(entity);
        return None;
    }
    Some(entity)
}

/// The scene is going, and the networks with it. Their roads go as every road does.
pub fn clear_road_networks(world: &mut World) {
    let Some(networks) = world.remove_resource::<RoadNetworks>() else {
        return;
    };
    for network in networks.all {
        free(world, &network);
        if let Some(entity) = network.entity.filter(|_| !network.authored) {
            world.despawn(entity);
        }
    }
}

fn free(world: &mut World, network: &Network) {
    let all = meshes(world);
    for material in network.styles.iter().filter_map(|s| s.materials.as_ref()) {
        for &made in material.iter().filter(|made| **made != 0) {
            all.free_material(made);
        }
    }
}

/// The rule `world.road_networks`: builds the roads within reach of the streaming `sources`, takes
/// down those that have left it, and all of a network's whose entity has gone.
pub fn update_road_networks(world: &mut World, sources: &[Vec3]) {
    let Some(mut networks) = world.remove_resource::<RoadNetworks>() else {
        return;
    };
    networks.all.retain_mut(|network| {
        let data = network.entity.and_then(|entity| {
            let alive = world.is_alive(entity);
            alive.then(|| world.get::<RoadNetworkData>(entity).copied())?
        });
        let Some(data) = data else {
            let pieces = (network.roads.iter().map(|road| &road.piece))
                .chain(network.nodes.iter().map(|node| &node.piece));
            for entity in pieces.filter_map(|piece| piece.built) {
                world.despawn(entity);
            }
            free(world, network);
            // Those of one whose entity never came have no owner to go with.
            if network.entity.is_none() && network.lanes > 0 {
                let graph = &mut api_traffic::all(world).traffic.graph;
                for lane in network.first_lane..network.first_lane + network.lanes {
                    graph.remove(lane);
                }
            }
            return false;
        };
        stream(world, network, &data, sources);
        true
    });
    // Anything a callback loaded meanwhile is kept; none can be, as no callback runs here.
    world.insert_resource(networks);
}

fn stream(world: &mut World, network: &mut Network, data: &RoadNetworkData, sources: &[Vec3]) {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let everywhere = data.reach <= 0.0;
    let far = |piece: &Piece| {
        let at = origin.local(piece.anchor);
        (sources.iter())
            .map(|source| piece.footprint.distance(*source - at))
            .fold(f32::INFINITY, f32::min)
    };
    // Every piece that should be there and is not, by how far off it is: roads, then junctions.
    let mut wanted: Vec<(f32, usize)> = Vec::new();
    let roads = network.roads.len();
    let pieces = (network.roads.iter_mut().map(|road| (true, &mut road.piece)))
        .chain((network.nodes.iter_mut()).map(|node| (!node.ends.is_empty(), &mut node.piece)));
    for (i, (real, piece)) in pieces.enumerate() {
        if !real || piece.failed {
            continue;
        }
        let distance = if everywhere { 0.0 } else { far(piece) };
        match piece.built {
            // One the game took away stays away while anyone is near.
            Some(entity) if distance > data.reach * HYSTERESIS => {
                world.despawn(entity);
                piece.built = None;
            }
            None if distance <= data.reach => wanted.push((distance, i)),
            _ => {}
        }
    }
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let begun = std::mem::replace(&mut network.begun, true);
    for (done, (distance, i)) in wanted.into_iter().enumerate() {
        if begun && done >= BUILT_A_STEP && distance > data.reach * AT_ONCE {
            break;
        }
        match i < roads {
            true => build_road(world, network, i, &origin),
            false => build_junction(world, network, i - roads, &origin),
        }
    }
    let built = (network.roads.iter().map(|road| &road.piece))
        .chain(network.nodes.iter().map(|node| &node.piece))
        .filter(|piece| piece.built.is_some())
        .count();
    if built as u32 != data.built
        && let Some(entity) = network.entity
        && let Some(data) = world.get_mut::<RoadNetworkData>(entity)
    {
        data.built = built as u32;
    }
}

/// A style's materials, made with its first road.
fn worn(world: &mut World, style: &mut Style) -> Vec<u32> {
    if let Some(made) = &style.materials {
        return made.clone();
    }
    let all = meshes(world);
    let made: Vec<u32> = (style.desc.materials.iter())
        .map(|m| m.as_ref().map_or(0, |m| all.add_material(made_from(m))))
        .collect();
    style.materials.insert(made).clone()
}

fn build_road(world: &mut World, network: &mut Network, i: usize, origin: &WorldOrigin) {
    let road = &mut network.roads[i];
    let style = &mut network.styles[road.piece.style];
    let at = origin.local(road.piece.anchor);
    let points: Vec<RoadPoint> = (road.points.iter())
        .map(|p| RoadPoint {
            position: p.position + at,
            ..*p
        })
        .collect();
    if style.desc.level_ground && !road.piece.levelled {
        let (shoulder, falloff) = (style.desc.shoulder, style.desc.falloff);
        api_roads::level_bed(world, &points, &style.shape, shoulder, falloff);
        road.piece.levelled = true;
    }
    let materials = worn(world, style);
    let shape = style.shape.clone();
    road.piece.built = api_roads::build(world, &points, shape, &materials, style.desc.collider);
    road.piece.failed = road.piece.built.is_none();
    if !road.piece.failed {
        api_roads::for_network(world);
    }
}

fn build_junction(world: &mut World, network: &mut Network, i: usize, origin: &WorldOrigin) {
    let node = &mut network.nodes[i];
    let style = &mut network.styles[node.piece.style];
    let at = origin.local(node.piece.anchor);
    let ends: Vec<RoadEnd> = (node.ends.iter())
        .map(|end| api_roads::moved(end, at))
        .collect();
    if style.desc.level_ground && !node.piece.levelled {
        api_roads::level_junction(world, &ends, style.desc.surface);
        node.piece.levelled = true;
    }
    let materials = worn(world, style);
    let desc = &style.desc;
    // Two that go over into one another have nobody to stop for.
    let line = if ends.len() > 2 { desc.stop_line } else { 0.0 };
    node.piece.built = api_roads::join(world, ends, desc.surface, line, &materials, desc.collider);
    node.piece.failed = node.piece.built.is_none();
    if !node.piece.failed {
        api_roads::for_network(world);
    }
}

// ----- What gameplay asks ---------------------------------------------------------------------

fn network(world: &World, entity: AckeeEntity) -> Option<&Network> {
    let entity = from_abi_entity(entity);
    let all = &world.resource::<RoadNetworks>()?.all;
    all.iter().find(|n| n.entity == Some(entity))
}

pub(crate) fn road_network_load(
    _: &mut HostState,
    world: &mut World,
    file: &str,
    reach: f32,
) -> AckeeEntity {
    if !reach.is_finite() || reach < 0.0 {
        return AckeeEntity::default();
    }
    let place = RoadNetworkPlace {
        file: file.to_owned(),
        reach,
        ..RoadNetworkPlace::default()
    };
    load_saved_network(world, &place).map_or_else(Default::default, to_abi_entity)
}

pub(crate) fn road_network_roads(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: SliceOut<'_, AckeeNetworkRoad>,
) -> u32 {
    let Some(network) = network(world, entity) else {
        return 0;
    };
    for (i, road) in network.roads.iter().enumerate() {
        let built = road.piece.built.filter(|road| world.is_alive(*road));
        out.set(
            i,
            AckeeNetworkRoad {
                id: road.id,
                from: road.from,
                to: road.to,
                map: network.styles[road.piece.style].desc.map,
                length: road.length,
                width: road.width,
                road: built.map_or_else(Default::default, to_abi_entity),
            },
        );
    }
    network.roads.len() as u32
}

pub(crate) fn road_network_nodes(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: SliceOut<'_, AckeeNetworkNode>,
) -> u32 {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let Some(network) = network(world, entity) else {
        return 0;
    };
    for (i, node) in network.nodes.iter().enumerate() {
        let built = node.piece.built.filter(|j| world.is_alive(*j));
        out.set(
            i,
            AckeeNetworkNode {
                position: abi_vec3(origin.local(node.piece.anchor)),
                radius: node.radius,
                id: node.id,
                roads: node.roads,
                junction: built.map_or_else(Default::default, to_abi_entity),
            },
        );
    }
    network.nodes.len() as u32
}

pub(crate) fn road_network_line(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    road: u32,
    offset: f32,
    out: SliceOut<'_, AckeeVec3>,
) -> u32 {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let Some(network) = network(world, entity).filter(|_| offset.is_finite()) else {
        return 0;
    };
    let Some(road) = network.roads.iter().find(|r| r.id == road) else {
        return 0;
    };
    let at = origin.local(road.piece.anchor);
    let aside;
    let line = match offset == 0.0 {
        true => &road.line,
        false => {
            let shape = &network.styles[road.piece.style].shape;
            aside = api_roads::surface_line(&road.points, shape, offset);
            &aside
        }
    };
    for (i, p) in line.iter().enumerate() {
        out.set(i, abi_vec3(*p + at));
    }
    line.len() as u32
}

pub(crate) fn road_network_lanes(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    road: u32,
    out: SliceOut<'_, u32>,
) -> u32 {
    let found = network(world, entity).and_then(|n| n.roads.iter().find(|r| r.id == road));
    let lanes = found.map_or(&[][..], |road| &road.lanes);
    for (i, lane) in lanes.iter().enumerate() {
        out.set(i, *lane);
    }
    lanes.len() as u32
}
