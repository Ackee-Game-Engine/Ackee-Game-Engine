//! Networks of roads from one file (ABI 1.65, ADR 0166).
//!
//! A `*.roads.ron` says what the roads of a town or a country look like, where they meet and where
//! they go. [`Context::road_network_load`], or `road_network` on a scene's entity, makes the
//! roads, the junctions, their colliders and their lanes from it. What is asked of a network here
//! is what a map or a route planner needs, and is there whether the road is built or not.
//!
//! On an older host every call answers `None` or nothing.

use ackee_script_api::*;

use crate::context::raw_vec3;
use crate::{Context, Entity, LaneId, Vec3};

/// A road of a network ([`Context::road_network_roads`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkRoad {
    /// Its id in the file, and its nodes'.
    pub id: u32,
    pub from: u32,
    pub to: u32,
    /// What its style says a map draws it as.
    pub map: u32,
    pub length: f32,
    pub width: f32,
    /// As it stands, with the query term [`Road`](crate::Road), while it is built.
    pub road: Option<Entity>,
}

/// A node of a network ([`Context::road_network_nodes`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkNode {
    /// Its id in the file.
    pub id: u32,
    pub position: Vec3,
    /// Metres from it that its roads stop short.
    pub radius: f32,
    /// How many roads meet there.
    pub roads: u32,
    /// The junction, with the query term [`RoadJunction`](crate::RoadJunction), while one is built.
    pub junction: Option<Entity>,
}

/// Everything a call that writes what fits and answers how many there are has to say.
fn all_of<T: Copy>(none: T, guess: usize, mut call: impl FnMut(*mut T, u32) -> u32) -> Vec<T> {
    let mut out = vec![none; guess];
    // Once more where the first guess was short.
    for _ in 0..2 {
        let room = out.len();
        let found = call(out.as_mut_ptr(), room as u32) as usize;
        out.resize(found, none);
        if found <= room {
            break;
        }
    }
    out
}

fn built(entity: AckeeEntity) -> Option<Entity> {
    (entity != AckeeEntity::default()).then_some(Entity(entity))
}

impl Context<'_> {
    /// Whether the host has the ABI 1.65 calls.
    pub fn has_road_networks(&self) -> bool {
        self.api().abi_minor >= ACKEE_ROAD_NETWORKS_MINOR
    }

    /// Lays the network of roads in a `*.roads.ron` of the game's and answers its entity, which has
    /// the query term [`RoadNetwork`](crate::RoadNetwork); despawning it takes the network away.
    /// Its lanes are there at once. Its roads and junctions are built within `reach` metres of a
    /// streaming source, or all of them at 0. `None` where the file cannot be used, with the reason
    /// in the log.
    pub fn road_network_load(&mut self, file: &str, reach: f32) -> Option<Entity> {
        if !self.has_road_networks() {
            return None;
        }
        let (at, length) = (file.as_ptr().cast(), file.len());
        built(host_call!(self, road_network_load, at, length, reach))
    }

    /// A network's roads, in the file's order.
    pub fn road_network_roads(&self, network: Entity) -> Vec<NetworkRoad> {
        if !self.has_road_networks() {
            return Vec::new();
        }
        let roads = all_of(AckeeNetworkRoad::default(), 256, |at, room| {
            host_call!(self, road_network_roads, network.0, at, room)
        });
        (roads.into_iter())
            .map(|road| NetworkRoad {
                id: road.id,
                from: road.from,
                to: road.to,
                map: road.map,
                length: road.length,
                width: road.width,
                road: built(road.road),
            })
            .collect()
    }

    /// A network's nodes, in the file's order.
    pub fn road_network_nodes(&self, network: Entity) -> Vec<NetworkNode> {
        if !self.has_road_networks() {
            return Vec::new();
        }
        let nodes = all_of(AckeeNetworkNode::default(), 256, |at, room| {
            host_call!(self, road_network_nodes, network.0, at, room)
        });
        (nodes.into_iter())
            .map(|node| NetworkNode {
                id: node.id,
                position: Vec3::new(node.position.x, node.position.y, node.position.z),
                radius: node.radius,
                roads: node.roads,
                junction: built(node.junction),
            })
            .collect()
    }

    /// The line of a road of a network, by the file's id, `offset` metres to the right of its middle
    /// on its surface, from its first node's end: what a map draws.
    pub fn road_network_line(&self, network: Entity, road: u32, offset: f32) -> Vec<Vec3> {
        if !self.has_road_networks() {
            return Vec::new();
        }
        let line = all_of(raw_vec3(Vec3::ZERO), 128, |at, room| {
            host_call!(self, road_network_line, network.0, road, offset, at, room)
        });
        (line.into_iter())
            .map(|p| Vec3::new(p.x, p.y, p.z))
            .collect()
    }

    /// The lanes of a road of a network, by the file's id: those from its first node to its second,
    /// then those back, each from the inside out.
    pub fn road_network_lanes(&self, network: Entity, road: u32) -> Vec<LaneId> {
        if !self.has_road_networks() {
            return Vec::new();
        }
        let lanes = all_of(0u32, 16, |at, room| {
            host_call!(self, road_network_lanes, network.0, road, at, room)
        });
        lanes.into_iter().map(LaneId).collect()
    }
}
