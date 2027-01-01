//! A network of roads as one file, `*.roads.ron` (ABI 1.65, ADR 0166): what its roads look like,
//! where they meet and where they go. Their geometry, their colliders, their lanes and the lines
//! of a map all come from it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::world_edits::EditMaterialDesc;

/// What a network's file is called after its own name.
pub const ROAD_NETWORK_SUFFIX: &str = ".roads.ron";

/// The most lanes one way, points across a road, material slots, and roads to a node.
pub const MAX_LANES: u32 = 8;
pub const MAX_SECTION: usize = 64;
pub const MAX_SLOTS: u32 = 32;
pub const MAX_ROADS: usize = 16;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoadNetworkDesc {
    /// The sorts of road there are, by name.
    pub styles: BTreeMap<String, RoadStyleDesc>,
    /// The places roads meet, end, or go over into one another.
    pub nodes: Vec<RoadNodeDesc>,
    pub roads: Vec<NetworkRoadDesc>,
}

/// A sort of road.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoadStyleDesc {
    /// The road cut across, left to right: metres from its middle, metres over its path, and the
    /// material of the strip from there to the next.
    pub section: Vec<(f32, f32, u32)>,
    /// By slot; the engine's own where there is none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<Option<EditMaterialDesc>>,
    /// The slot of sides, walls, undersides and supports.
    pub structure: u32,
    /// The slot traffic runs on, which junctions pave across.
    pub surface: u32,
    pub deck: f32,
    pub bridge_above: f32,
    pub buried_below: f32,
    /// Metres between supports; none at 0.
    pub support_spacing: f32,
    pub support_width: f32,
    /// Whether the ground is levelled under it, `shoulder` metres past its sides, easing out over
    /// `falloff` more.
    pub level_ground: bool,
    pub shoulder: f32,
    pub falloff: f32,
    pub collider: bool,
    /// How wide the line across its mouth at a junction is; none at 0.
    pub stop_line: f32,
    pub lanes: Option<RoadLanesDesc>,
    /// What a map draws it as: a number with the game's own meaning.
    pub map: u32,
}

impl Default for RoadStyleDesc {
    fn default() -> Self {
        Self {
            section: vec![(-4.0, 0.0, 0), (4.0, 0.0, 0)],
            materials: Vec::new(),
            structure: 1,
            surface: 0,
            deck: 0.8,
            bridge_above: 3.0,
            buried_below: 6.0,
            support_spacing: 24.0,
            support_width: 1.2,
            level_ground: false,
            shoulder: 1.0,
            falloff: 6.0,
            collider: true,
            stop_line: 0.0,
            lanes: None,
            map: 0,
        }
    }
}

/// The lanes of a sort of road.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoadLanesDesc {
    /// Lanes from the road's first node to its second, and back.
    pub forward: u32,
    pub backward: u32,
    pub width: f32,
    /// Metres between the two directions.
    pub median: f32,
    /// Metres a second, along it and over the junctions at its ends.
    pub speed: f32,
    pub turning_speed: f32,
    pub kinds: u32,
    pub priority: i32,
    pub keep_left: bool,
}

impl Default for RoadLanesDesc {
    fn default() -> Self {
        Self {
            forward: 1,
            backward: 1,
            width: 3.5,
            median: 0.0,
            speed: 14.0,
            turning_speed: 7.0,
            kinds: 1,
            priority: 0,
            keep_left: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadNodeDesc {
    pub id: u32,
    /// Absolute metres, at the height of the roads' surface.
    pub at: [f64; 3],
    /// Metres from it that the roads stop short, to leave room for the junction; as many as they
    /// need without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkRoadDesc {
    pub id: u32,
    pub style: String,
    /// The nodes it goes between.
    pub from: u32,
    pub to: u32,
    /// The points it goes through on the way, absolute.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<[f64; 3]>,
    /// How far its right side is turned up at each of `from`, `through` and `to`, in radians;
    /// level where the list ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub banks: Vec<f32>,
}

/// An entity's `road_network`: the file it has the roads of.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoadNetworkPlace {
    /// A `*.roads.ron`, relative to the asset directory.
    pub file: String,
    /// Metres from a streaming source within which its roads are built; everywhere at 0. Its
    /// lanes and its lines are there wherever anyone is.
    pub reach: f32,
    /// The id of its first lane, the rest following in order; the next free one at 0. A save
    /// writes the one it had.
    #[serde(skip_serializing_if = "is_zero")]
    pub first_lane: u32,
    /// The roads and the nodes whose ground is level already: a save's to write.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub levelled_roads: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub levelled_nodes: Vec<u32>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

impl RoadNetworkDesc {
    /// Reads one and sees that it adds up.
    pub fn parse(text: &str) -> Result<Self, String> {
        let network: Self = ron::from_str(text).map_err(|error| error.to_string())?;
        match network.problems() {
            problems if problems.is_empty() => Ok(network),
            problems => Err(problems.join("; ")),
        }
    }

    /// The files its roads wear.
    pub fn references(&self) -> Vec<String> {
        let worn = |material: &Option<EditMaterialDesc>| match material {
            Some(EditMaterialDesc::File(file)) => Some(file.clone()),
            Some(EditMaterialDesc::Params { texture, .. }) => texture.clone(),
            None => None,
        };
        (self.styles.values())
            .flat_map(|style| style.materials.iter().filter_map(worn))
            .collect()
    }

    /// What does not add up in it.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (name, style) in &self.styles {
            if let Some(problem) = style.problem() {
                problems.push(format!("style `{name}`: {problem}"));
            }
        }
        let mut nodes = BTreeSet::new();
        for node in &self.nodes {
            if node.id == 0 || !nodes.insert(node.id) {
                problems.push(format!("node {}: every node has an id of its own", node.id));
            }
            let sound = node.at.iter().all(|v| v.is_finite())
                && node.radius.is_none_or(|r| r.is_finite() && r >= 0.0);
            if !sound {
                problems.push(format!("node {}: a number is none", node.id));
            }
        }
        let mut roads = BTreeSet::new();
        let mut meeting: BTreeMap<u32, usize> = BTreeMap::new();
        for road in &self.roads {
            let id = road.id;
            if id == 0 || !roads.insert(id) {
                problems.push(format!("road {id}: every road has an id of its own"));
            }
            if !self.styles.contains_key(&road.style) {
                problems.push(format!("road {id}: there is no style `{}`", road.style));
            }
            for node in [road.from, road.to] {
                if !nodes.contains(&node) {
                    problems.push(format!("road {id}: there is no node {node}"));
                }
                *meeting.entry(node).or_default() += 1;
            }
            if road.from == road.to {
                problems.push(format!("road {id}: it ends at the node it begins at"));
            }
            let sound = road.through.iter().flatten().all(|v| v.is_finite())
                && road.banks.iter().all(|v| v.is_finite());
            if !sound {
                problems.push(format!("road {id}: a number is none"));
            }
        }
        for (node, count) in meeting {
            if count > MAX_ROADS {
                problems.push(format!("node {node}: over {MAX_ROADS} roads meet there"));
            }
        }
        problems
    }
}

impl RoadStyleDesc {
    fn problem(&self) -> Option<&'static str> {
        let numbers = [
            self.deck,
            self.bridge_above,
            self.buried_below,
            self.support_spacing,
            self.support_width,
            self.shoulder,
            self.falloff,
            self.stop_line,
        ];
        if !numbers.iter().all(|n| n.is_finite() && *n >= 0.0) {
            return Some("a number is negative or none");
        }
        let across = (2..=MAX_SECTION).contains(&self.section.len())
            && self
                .section
                .iter()
                .all(|p| p.0.is_finite() && p.1.is_finite())
            && self.section.windows(2).all(|w| w[0].0 <= w[1].0);
        if !across {
            return Some("its section needs 2 to 64 points, from left to right");
        }
        if self.structure >= MAX_SLOTS || self.section.iter().any(|p| p.2 >= MAX_SLOTS) {
            return Some("its slots go from 0 to 31");
        }
        let strips = &self.section[..self.section.len() - 1];
        if !strips.iter().any(|p| p.2 == self.surface) {
            return Some("no strip of its section is its surface");
        }
        let lanes = self.lanes.as_ref()?;
        let sound = lanes.forward <= MAX_LANES
            && lanes.backward <= MAX_LANES
            && [lanes.width, lanes.speed, lanes.turning_speed]
                .iter()
                .all(|n| n.is_finite() && *n > 0.0)
            && lanes.median.is_finite()
            && lanes.median >= 0.0
            && lanes.kinds != 0;
        (!sound).then_some("its lanes need a width, speeds and kinds, and are at most 8 each way")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOWN: &str = r#"(
        styles: {"street": (lanes: Some(()))},
        nodes: [(id: 1, at: (0, 0, 0)), (id: 2, at: (100, 0, 0), radius: Some(9))],
        roads: [(id: 7, style: "street", from: 1, to: 2)],
    )"#;

    #[test]
    fn a_network_says_only_what_it_means() {
        let town = RoadNetworkDesc::parse(TOWN).expect("the rest has defaults");
        assert_eq!(town.nodes[1].radius, Some(9.0));
        assert_eq!(town.styles["street"].lanes, Some(RoadLanesDesc::default()));
        let written = ron::to_string(&town).expect("written");
        assert_eq!(RoadNetworkDesc::parse(&written), Ok(town));
    }

    #[test]
    fn a_network_that_does_not_add_up_says_why() {
        let broken = TOWN
            .replace("to: 2)", "to: 3)")
            .replace("id: 7, style: \"street\"", "id: 0, style: \"lane\"");
        let problem = RoadNetworkDesc::parse(&broken).expect_err("refused");
        for word in ["no node 3", "no style `lane`", "an id of its own"] {
            assert!(problem.contains(word), "{problem}");
        }
        let broken = TOWN.replace("(lanes", "(section: [(4, 0, 0), (-4, 0, 0)], lanes");
        assert!(
            RoadNetworkDesc::parse(&broken)
                .expect_err("refused")
                .contains("left to right")
        );
        assert!(RoadNetworkDesc::parse("(roods: [])").is_err());
    }
}
