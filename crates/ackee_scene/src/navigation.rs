//! Navigation in a scene: the `environment.navigation` section (agent types, bake settings,
//! area types) and the two entity sections the editor places, `nav_link` and `nav_area`.
//!
//! The bake itself is `ackee_nav`'s ([ADR 0055](../../../docs/adr/0055-navigation-meshes.md));
//! this is only what a scene file says. A scene without the section has no navigation at all,
//! which is what every scene written before Phase 27 is.

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// `environment.navigation`: what to bake, for whom, and how finely.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavigationDesc {
    /// The kinds of agent, each with a mesh (or, flying, a grid) of its own. Gameplay looks
    /// them up by name.
    pub agents: Vec<NavAgentDesc>,
    /// The voxel's width and depth, in metres.
    pub cell_size: f32,
    /// The voxel's height, in metres.
    pub cell_height: f32,
    /// A tile's width and depth, in cells. A tile is what rebakes when a gate opens.
    pub tile_size: u32,
    /// The box that is baked. Left out, the bounds of everything collected, a little grown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<NavBoundsDesc>,
    /// The collision layers whose colliders are floor and walls. Empty is every layer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Area types beyond the two built in (`none`, 0, and `walkable`, 1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<NavAreaTypeDesc>,
    /// Islands smaller than this many square metres are dropped.
    pub min_region_area: f32,
    /// Regions smaller than this many square metres merge into a neighbour.
    pub merge_region_area: f32,
    /// Walls are split into edges no longer than this, in metres.
    pub max_edge_len: f32,
    /// How far a simplified wall may stray from the voxels, in cells.
    pub max_edge_error: f32,
    /// The spacing of the detail mesh's height samples, in metres; zero skips it.
    pub detail_sample_dist: f32,
    /// How far the detail mesh may stray from the floor, in metres.
    pub detail_max_error: f32,
    /// A flying agent's grid cell, in metres.
    pub fly_cell_size: f32,
    /// Bakes again, while the game runs, around ground that is dug or raised, runtime meshes
    /// with a collider that come and go, and (with a `water` area) water that rises or drains
    /// (ADR 0162). Off, gameplay asks for what it changed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub follow_edits: bool,
}

impl Default for NavigationDesc {
    fn default() -> Self {
        Self {
            agents: vec![NavAgentDesc::default()],
            cell_size: 0.3,
            cell_height: 0.2,
            tile_size: 48,
            bounds: None,
            layers: Vec::new(),
            areas: Vec::new(),
            min_region_area: 6.0,
            merge_region_area: 36.0,
            max_edge_len: 12.0,
            max_edge_error: 1.3,
            detail_sample_dist: 1.8,
            detail_max_error: 0.2,
            fly_cell_size: 1.0,
            follow_edits: false,
        }
    }
}

/// A box in world space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct NavBoundsDesc {
    /// The corner with the lowest coordinates.
    pub min: [f32; 3],
    /// The corner with the highest coordinates.
    pub max: [f32; 3],
}

/// One kind of agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavAgentDesc {
    /// Looked up by name from gameplay.
    pub name: String,
    /// Kept this far from every wall, in metres.
    pub radius: f32,
    /// The clearance it needs overhead, in metres.
    pub height: f32,
    /// The highest step it walks up, in metres.
    pub step_height: f32,
    /// The steepest slope it walks, in degrees.
    pub max_slope: f32,
    /// Ledges this high or lower get generated one-way `drop` links. Zero is none.
    #[serde(skip_serializing_if = "is_zero")]
    pub drop_height: f32,
    /// Walls this high or lower get generated two-way `climb` links. Zero is none.
    #[serde(skip_serializing_if = "is_zero")]
    pub climb_height: f32,
    /// Flies: a 3D grid rather than a walking mesh.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fly: bool,
    /// Costs per area name for this agent, over the area types' own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub area_costs: Vec<NavAreaCostDesc>,
    /// Areas it never enters.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_areas: Vec<String>,
    /// Link kinds it never takes (`jump`, `drop`, `ladder`, `lift`, `climb`, `custom`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_links: Vec<String>,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl Default for NavAgentDesc {
    fn default() -> Self {
        Self {
            name: "human".into(),
            radius: 0.4,
            height: 1.8,
            step_height: 0.45,
            max_slope: 45.0,
            drop_height: 0.0,
            climb_height: 0.0,
            fly: false,
            area_costs: Vec::new(),
            excluded_areas: Vec::new(),
            excluded_links: Vec::new(),
        }
    }
}

/// An area type: its name, its id (2 to 63) and what walking a metre through it costs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavAreaTypeDesc {
    /// How volumes, links and gameplay name it.
    pub name: String,
    /// 2 to 63; 0 (`none`) and 1 (`walkable`) are built in.
    pub id: u8,
    /// Multiplies distance walked through it (1 is plain ground).
    pub cost: f32,
}

impl Default for NavAreaTypeDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            id: 2,
            cost: 1.0,
        }
    }
}

/// One agent's cost for one area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct NavAreaCostDesc {
    /// The area's name.
    pub area: String,
    /// Multiplies distance walked through it.
    pub cost: f32,
}

/// What a `nav_link` is. The names are what scenes write and gameplay reads back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum NavLinkKindDesc {
    /// A jump across a gap or onto something.
    #[default]
    Jump,
    /// A drop off a ledge.
    Drop,
    /// A ladder.
    Ladder,
    /// A lift or an elevator.
    Lift,
    /// Climbing a wall or crossing a ceiling.
    Climb,
    /// Anything else the game handles itself.
    Custom,
}

/// A `nav_link` entity section: the entity is where the link starts and `end` (in its local
/// frame) is where it lands, so moving the entity moves the link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NavLinkDesc {
    /// Where the link lands, in the entity's local frame.
    pub end: [f32; 3],
    /// What it is.
    pub kind: NavLinkKindDesc,
    /// Usable both ways.
    pub bidirectional: bool,
    /// Each end snaps to the mesh within this distance, in metres.
    #[reflect(range(0.1, 5.0), step = 0.1)]
    pub radius: f32,
    /// Multiplies the link's length into its cost.
    #[reflect(range(0.0, 100.0), step = 0.1)]
    pub cost: f32,
    /// The area it counts as, by name (empty is `walkable`).
    pub area: String,
    /// The agent types that may use it, by name; empty is every one.
    pub agents: Vec<String>,
    /// Whether it starts enabled (gameplay switches it on and off).
    pub enabled: bool,
}

impl Default for NavLinkDesc {
    fn default() -> Self {
        Self {
            end: [0.0, 0.0, -2.0],
            kind: NavLinkKindDesc::Jump,
            bidirectional: false,
            radius: 0.8,
            cost: 1.0,
            area: String::new(),
            agents: Vec::new(),
            enabled: true,
        }
    }
}

/// A `nav_area` entity section: a box, centred on the entity and turned and scaled with it,
/// that paints an area onto the floor inside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NavAreaDesc {
    /// The area's name: `none` cuts a hole, `walkable` is plain ground, anything else is one of
    /// `environment.navigation.areas`.
    pub area: String,
    /// The box's size in metres, in the entity's local frame.
    pub size: [f32; 3],
}

impl Default for NavAreaDesc {
    fn default() -> Self {
        Self {
            area: "walkable".into(),
            size: [4.0, 2.0, 4.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_navigation_section_round_trips_through_ron() {
        let desc = NavigationDesc {
            agents: vec![
                NavAgentDesc::default(),
                NavAgentDesc {
                    name: "wisp".into(),
                    fly: true,
                    ..NavAgentDesc::default()
                },
            ],
            areas: vec![NavAreaTypeDesc {
                name: "water".into(),
                id: 2,
                cost: 3.0,
            }],
            bounds: Some(NavBoundsDesc {
                min: [-10.0, -1.0, -10.0],
                max: [10.0, 5.0, 10.0],
            }),
            ..NavigationDesc::default()
        };
        let text = ron::to_string(&desc).unwrap();
        assert_eq!(ron::from_str::<NavigationDesc>(&text).unwrap(), desc);
        // A section that says only its agents takes the defaults for the rest.
        let short: NavigationDesc =
            ron::from_str("(agents: [(name: \"hollow\", radius: 0.5)])").unwrap();
        assert_eq!(short.agents[0].name, "hollow");
        assert_eq!(short.agents[0].height, 1.8);
        assert_eq!(short.cell_size, 0.3);
    }

    #[test]
    fn a_link_section_reads_its_kind_by_name() {
        let link: NavLinkDesc =
            ron::from_str("(end: (0.0, 3.0, -1.0), kind: Ladder, bidirectional: true)").unwrap();
        assert_eq!(link.kind, NavLinkKindDesc::Ladder);
        assert!(link.bidirectional && link.enabled);
    }
}
