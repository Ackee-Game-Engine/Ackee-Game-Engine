//! What a scene says about traffic (ABI 1.63, ADR 0164): its lanes, and who drives on them. A
//! save writes them the same way.

use serde::{Deserialize, Serialize};

/// A scene's `lanes`: one-way lanes, by ids the scene and its game name them by, and the ways
/// between them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LanesDesc {
    pub lanes: Vec<LaneEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<WayEntry>,
    /// Lanes side by side that drivers may change between.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub beside: Vec<(u32, u32)>,
    /// Lanes no driver may enter for now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub timetables: Vec<TimetableEntry>,
    /// Metres from a camera within which drivers that are vehicles are moved by the physics.
    #[serde(skip_serializing_if = "is_zero")]
    pub physics_reach: f32,
    /// The greatest id there has been, so a lane that has gone does not lend its to another.
    #[serde(skip_serializing_if = "is_zero_id")]
    pub last_id: u32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_zero_id(v: &u32) -> bool {
    *v == 0
}

fn is_zero_rank(v: &i32) -> bool {
    *v == 0
}

fn one() -> u32 {
    1
}

fn width() -> f32 {
    3.5
}

fn speed() -> f32 {
    14.0
}

/// What a lane or a way was made for, and goes with: a road or a junction of a save's
/// `world_edits`, by its place in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaneOwner {
    Road(u32),
    Junction(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneEntry {
    pub id: u32,
    /// Its middle in the order it is driven, from `at`.
    pub points: Vec<[f32; 3]>,
    /// An absolute position the points are measured from.
    #[serde(default, skip_serializing_if = "at_origin")]
    pub at: [f64; 3],
    #[serde(default = "width")]
    pub width: f32,
    /// Metres a second.
    #[serde(default = "speed")]
    pub speed: f32,
    /// Who may use it, as bits with the game's own meaning.
    #[serde(default = "one")]
    pub kinds: u32,
    #[serde(default, skip_serializing_if = "is_zero_rank")]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<LaneOwner>,
}

fn at_origin(at: &[f64; 3]) -> bool {
    *at == [0.0; 3]
}

/// A way from the end of one lane into another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WayEntry {
    pub from: u32,
    pub to: u32,
    /// The id of the connector laid where the lanes' ends are apart; the next free one at 0.
    #[serde(default, skip_serializing_if = "is_zero_id")]
    pub id: u32,
    #[serde(default = "speed")]
    pub speed: f32,
    /// Who goes first where ways cross: the greater.
    #[serde(default, skip_serializing_if = "is_zero_rank")]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<LaneOwner>,
}

/// Stops called at one after another, round and round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimetableEntry {
    /// A lane, metres along it, and the least seconds to stand there.
    pub stops: Vec<(u32, f32, f32)>,
    /// The least seconds between one leaving a stop and the next.
    #[serde(default)]
    pub headway: f32,
}

/// An entity's `traffic` section: it drives along the scene's lanes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrafficDriverDesc {
    pub lane: u32,
    /// Metres from the lane's start.
    pub distance: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub speed: f32,
    /// A lane and metres along it; without one it wanders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<(u32, f32)>,
    /// A timetable, counted from 1, and the stop it goes to, counted from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timetable: Option<(u32, u32)>,
    pub kinds: u32,
    pub length: f32,
    /// How high the entity stands over the lane.
    #[serde(skip_serializing_if = "is_zero")]
    pub height: f32,
    /// A share of each lane's speed it drives at.
    pub pace: f32,
    pub acceleration: f32,
    pub braking: f32,
    /// Seconds kept behind the one in front, and metres when they stand.
    pub headway: f32,
    pub gap: f32,
    /// Out of others' way once it has arrived.
    pub pulls_over: bool,
    /// What the ways it wanders are picked by; its place in the scene at 0.
    #[serde(skip_serializing_if = "is_zero_id")]
    pub seed: u32,
}

impl Default for TrafficDriverDesc {
    fn default() -> Self {
        Self {
            lane: 0,
            distance: 0.0,
            speed: 0.0,
            goal: None,
            timetable: None,
            kinds: 1,
            length: 4.5,
            height: 0.0,
            pace: 1.0,
            acceleration: 1.8,
            braking: 2.5,
            headway: 1.2,
            gap: 2.0,
            pulls_over: false,
            seed: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_writes_only_what_it_means() {
        let lanes: LanesDesc = ron::from_str(
            "(lanes: [(id: 3, points: [(0.0, 0.0, 0.0), (9.0, 0.0, 0.0)])], ways: [(from: 3, to: 3)])",
        )
        .expect("the rest has defaults");
        assert_eq!((lanes.lanes[0].kinds, lanes.lanes[0].speed), (1, 14.0));
        assert!(lanes.ways[0].owner.is_none() && lanes.physics_reach == 0.0);
        let written = ron::to_string(&lanes).expect("written");
        assert!(!written.contains("owner") && !written.contains("closed"));
        assert_eq!(ron::from_str::<LanesDesc>(&written).expect("read"), lanes);
        let driver: TrafficDriverDesc = ron::from_str("(lane: 3)").expect("the rest has defaults");
        assert_eq!(driver.length, 4.5);
    }
}
