//! Environment queries (Phase 45d): points around an agent or what it knows of, scored for
//! cover, flanking and the like.
//!
//! A `*.query.ron` file names a generator -- a ring, a grid or random reachable points on the
//! navigation mesh, around the agent or around a blackboard key; since Phase 87f also rings
//! within rings (a donut), a fan in front of something (a cone), points along the straight
//! line between two things and along the path walked between them -- and the tests that filter
//! and score its points: distance to something, line of sight from something, path length
//! from something, and the dot product of something's facing with the way to the point.
//!
//! ```ron
//! (
//!     generator: ring(around: agent, radius: 6.0, count: 16),
//!     tests: [
//!         (test: line_of_sight(from: key("target")), filter: Some((0.0, 0.0))),
//!         (test: distance(to: key("target")), weight: 1.0),
//!         (test: path_length(from: agent), weight: -0.5),
//!     ],
//! )
//! ```
//!
//! **Scores.** Each scoring test's values are scaled to 0..1 across the points that survived
//! the filters and multiplied by its weight (negative prefers low values); a point's score is
//! the sum. **Ranking** is by score, highest first, and points with equal scores keep the
//! order they were generated in, so the answer is the same every run and in every language,
//! which all ask the engine the same question.

use std::path::Path;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_scene::hierarchy::world_transform;
use serde::{Deserialize, Serialize};

use crate::blackboard::BlackboardValue;

/// The file name suffix of environment queries.
pub const QUERY_EXTENSION: &str = ".query.ron";

/// Where a generator centres or a test measures from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryContext {
    /// The agent the query runs for.
    Agent,
    /// A blackboard key of the agent: an entity (where it is, facing its way) or a vector (a
    /// point, facing the agent's way).
    Key(String),
}

/// How the candidate points are made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Generator {
    /// `count` points evenly round a circle, the first in the context's forward direction.
    Ring {
        around: QueryContext,
        radius: f32,
        count: u32,
    },
    /// A square grid out to `half_extent` each side, row by row from -X -Z.
    Grid {
        around: QueryContext,
        half_extent: f32,
        spacing: f32,
    },
    /// `count` random reachable points within `radius` on the navigation mesh, each from its
    /// own seed, so the same query in the same world finds the same points.
    Navmesh {
        around: QueryContext,
        radius: f32,
        count: u32,
    },
    /// Phase 87f: `rings` rings from `inner` to `outer` metres (one ring at `inner` when there is
    /// one), `count` points each as a ring makes them, innermost first.
    Donut {
        around: QueryContext,
        inner: f32,
        outer: f32,
        rings: u32,
        count: u32,
    },
    /// Phase 87f: a fan in the context's forward direction, `angle` degrees wide: `rows` rows
    /// out to `range` (the first a row's step out), each `count` points from left to right.
    Cone {
        around: QueryContext,
        angle: f32,
        range: f32,
        rows: u32,
        count: u32,
    },
    /// Phase 87f: points every `spacing` metres along the straight line from one context to
    /// another, both ends included.
    Line {
        from: QueryContext,
        to: QueryContext,
        spacing: f32,
    },
    /// Phase 87f: points every `spacing` metres along the path walked on the navigation mesh
    /// from one context to another, both ends included; none without a whole path.
    Path {
        from: QueryContext,
        to: QueryContext,
        spacing: f32,
    },
}

/// The most points a generator makes, so a typing slip (a spacing of 0.0001) cannot stall a
/// step.
pub const MAX_POINTS: usize = 4096;

/// Points every `spacing` along a polyline, its first and last points included.
fn along(points: &[Vec3], spacing: f32) -> Vec<Vec3> {
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    if spacing <= 0.0 || !spacing.is_finite() {
        return Vec::new();
    }
    let mut out = vec![first];
    // How far along the current segment the next point is.
    let mut carried = 0.0f32;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = (b - a).length();
        if length <= 0.0 {
            continue;
        }
        let mut at = spacing - carried;
        while at <= length + 1e-5 && out.len() < MAX_POINTS {
            out.push(a + (b - a) * (at / length).min(1.0));
            at += spacing;
        }
        carried = length - (at - spacing);
    }
    let last = *points.last().expect("not empty");
    if out.last().is_some_and(|p| (*p - last).length() > 1e-4) && out.len() < MAX_POINTS {
        out.push(last);
    }
    out
}

/// A level direction from a forward vector, -Z when it has none.
fn level(forward: Vec3) -> Vec3 {
    Vec3::new(forward.x, 0.0, forward.z)
        .try_normalize()
        .unwrap_or(Vec3::NEG_Z)
}

/// What a test measures of a point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    /// Metres from the context to the point.
    Distance { to: QueryContext },
    /// 1 when a ray from the context, `height` metres up, reaches the point as high up without
    /// hitting anything on the layers (all of them when empty), 0 when it does not.
    LineOfSight {
        from: QueryContext,
        #[serde(default = "eye_height")]
        height: f32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        layers: Vec<String>,
    },
    /// Metres walked from the context to the point on the navigation mesh. A point with no
    /// path is always filtered out.
    PathLength { from: QueryContext },
    /// The dot product of the context's forward direction with the direction from it to the
    /// point: 1 straight ahead, -1 behind. Flanking prefers values near 0.
    Dot { from: QueryContext },
}

fn eye_height() -> f32 {
    1.6
}

fn one() -> f32 {
    1.0
}

/// One test: what it measures, the range a point's value must be in to stay, and how much its
/// value counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryTest {
    pub test: TestKind,
    /// The inclusive range a point's value must be in to survive; no filter without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<(f32, f32)>,
    /// How much the scaled value adds to the score; 0 makes it a filter only.
    #[serde(default = "one")]
    pub weight: f32,
}

/// A `*.query.ron` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryDesc {
    pub generator: Generator,
    /// The navigation agent type the mesh tests use; the first one without a name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nav_agent: String,
    #[serde(default)]
    pub tests: Vec<QueryTest>,
}

impl QueryDesc {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text =
            ackee_vfs::read_to_string(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }
}

/// How far apart, relative to their size, a test's values must be to count as different.
const RANGE_SLACK: f32 = 1e-4;

/// One answer: a point and its score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueryItem {
    pub position: Vec3,
    pub score: f32,
}

/// A context's place and facing for an agent; `None` when its key is missing or empty.
fn place(world: &World, agent: Entity, context: &QueryContext) -> Option<(Vec3, Vec3)> {
    let own = world_transform(world, agent)?;
    match context {
        QueryContext::Agent => Some((own.translation, own.forward())),
        QueryContext::Key(key) => match crate::blackboard::blackboard_get(world, agent, key)? {
            BlackboardValue::Entity(0) => None,
            BlackboardValue::Entity(bits) => {
                let t = world_transform(world, Entity::from_bits(bits))?;
                Some((t.translation, t.forward()))
            }
            BlackboardValue::Vector(v) => Some((Vec3::from_array(v), own.forward())),
            _ => None,
        },
    }
}

/// The points a generator makes, in order.
fn generate(world: &World, agent: Entity, generator: &Generator, nav_agent: usize) -> Vec<Vec3> {
    match generator {
        Generator::Ring {
            around,
            radius,
            count,
        } => {
            let Some((centre, forward)) = place(world, agent, around) else {
                return Vec::new();
            };
            let flat = Vec3::new(forward.x, 0.0, forward.z)
                .try_normalize()
                .unwrap_or(Vec3::NEG_Z);
            let start = flat.z.atan2(flat.x);
            (0..*count)
                .map(|i| {
                    let angle = start + std::f32::consts::TAU * i as f32 / *count as f32;
                    centre + Vec3::new(angle.cos(), 0.0, angle.sin()) * *radius
                })
                .collect()
        }
        Generator::Grid {
            around,
            half_extent,
            spacing,
        } => {
            let Some((centre, _)) = place(world, agent, around) else {
                return Vec::new();
            };
            if *spacing <= 0.0 {
                return Vec::new();
            }
            let steps = (half_extent / spacing).floor() as i32;
            let mut points = Vec::new();
            for z in -steps..=steps {
                for x in -steps..=steps {
                    points.push(centre + Vec3::new(x as f32 * spacing, 0.0, z as f32 * spacing));
                }
            }
            points
        }
        Generator::Donut {
            around,
            inner,
            outer,
            rings,
            count,
        } => {
            let Some((centre, forward)) = place(world, agent, around) else {
                return Vec::new();
            };
            let flat = level(forward);
            let start = flat.z.atan2(flat.x);
            let mut points = Vec::new();
            for ring in 0..*rings {
                let radius = if *rings <= 1 {
                    *inner
                } else {
                    inner + (outer - inner) * ring as f32 / (*rings - 1) as f32
                };
                for i in 0..*count {
                    let angle = start + std::f32::consts::TAU * i as f32 / *count as f32;
                    points.push(centre + Vec3::new(angle.cos(), 0.0, angle.sin()) * radius);
                }
            }
            points.truncate(MAX_POINTS);
            points
        }
        Generator::Cone {
            around,
            angle,
            range,
            rows,
            count,
        } => {
            let Some((centre, forward)) = place(world, agent, around) else {
                return Vec::new();
            };
            let flat = level(forward);
            let heading = flat.z.atan2(flat.x);
            let half = angle.clamp(0.0, 360.0).to_radians() * 0.5;
            let mut points = Vec::new();
            for row in 1..=*rows {
                let distance = range * row as f32 / *rows as f32;
                for i in 0..*count {
                    // Left to right, looking along the heading: from +half to -half.
                    let t = if *count <= 1 {
                        0.5
                    } else {
                        i as f32 / (*count - 1) as f32
                    };
                    let a = heading - half + 2.0 * half * t;
                    points.push(centre + Vec3::new(a.cos(), 0.0, a.sin()) * distance);
                }
            }
            points.truncate(MAX_POINTS);
            points
        }
        Generator::Line { from, to, spacing } => {
            let (Some((a, _)), Some((b, _))) = (place(world, agent, from), place(world, agent, to))
            else {
                return Vec::new();
            };
            along(&[a, b], *spacing)
        }
        Generator::Path { from, to, spacing } => {
            let (Some((a, _)), Some((b, _)), Some(nav)) = (
                place(world, agent, from),
                place(world, agent, to),
                world.resource::<ackee_nav::NavWorld>(),
            ) else {
                return Vec::new();
            };
            match nav.find_path(nav_agent, a, b) {
                Some(path) if !path.partial => {
                    let corners: Vec<Vec3> = path.points.iter().map(|p| p.pos).collect();
                    along(&corners, *spacing)
                }
                _ => Vec::new(),
            }
        }
        Generator::Navmesh {
            around,
            radius,
            count,
        } => {
            let (Some((centre, _)), Some(nav)) = (
                place(world, agent, around),
                world.resource::<ackee_nav::NavWorld>(),
            ) else {
                return Vec::new();
            };
            // The navmesh's random point is in a polygon that reaches into the circle, not
            // necessarily in the circle: a large floor polygon gives points far outside it.
            (0..*count)
                .filter_map(|i| {
                    nav.random_point(nav_agent, centre, *radius, 0x5EED_0000 + u64::from(i))
                })
                .filter(|p| (p.x - centre.x).hypot(p.z - centre.z) <= *radius)
                .collect()
        }
    }
}

/// How long a path is, metres; `None` without one.
fn path_length(world: &World, nav_agent: usize, from: Vec3, to: Vec3) -> Option<f32> {
    let nav = world.resource::<ackee_nav::NavWorld>()?;
    let path = nav.find_path(nav_agent, from, to)?;
    if path.partial {
        return None;
    }
    Some(
        path.points
            .windows(2)
            .map(|w| (w[1].pos - w[0].pos).length())
            .sum(),
    )
}

/// Runs a query for `agent`: the points that survived the filters, best first.
pub fn run_query(world: &World, agent: Entity, query: &QueryDesc) -> Vec<QueryItem> {
    let nav_agent = world
        .resource::<ackee_nav::NavWorld>()
        .and_then(|nav| {
            if query.nav_agent.is_empty() {
                Some(0)
            } else {
                nav.agent_index(&query.nav_agent)
            }
        })
        .unwrap_or(0);
    let mut points: Vec<(usize, Vec3)> = generate(world, agent, &query.generator, nav_agent)
        .into_iter()
        .enumerate()
        .collect();
    let physics = world.resource::<Physics>();
    // Each test's value per surviving point, in test order.
    let mut values: Vec<Vec<f32>> = Vec::new();
    for test in &query.tests {
        let measured: Vec<Option<f32>> = points
            .iter()
            .map(|&(_, point)| measure(world, physics, agent, nav_agent, &test.test, point))
            .collect();
        let keep: Vec<bool> = measured
            .iter()
            .map(|value| match (value, test.filter) {
                (None, _) => false,
                (Some(v), Some((min, max))) => *v >= min && *v <= max,
                (Some(_), None) => true,
            })
            .collect();
        let mut index = 0;
        points.retain(|_| {
            index += 1;
            keep[index - 1]
        });
        for column in &mut values {
            let mut index = 0;
            column.retain(|_| {
                index += 1;
                keep[index - 1]
            });
        }
        values.push(
            measured
                .into_iter()
                .zip(&keep)
                .filter(|(_, k)| **k)
                .map(|(v, _)| v.unwrap_or(0.0))
                .collect(),
        );
    }
    let mut items: Vec<(usize, QueryItem)> = points
        .iter()
        .enumerate()
        .map(|(row, &(order, position))| {
            let score = query
                .tests
                .iter()
                .zip(&values)
                .filter(|(test, _)| test.weight != 0.0)
                .map(|(test, column)| {
                    let (min, max) = column
                        .iter()
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                            (lo.min(*v), hi.max(*v))
                        });
                    // Values that differ by no more than rounding are equal: scaling the
                    // rounding up to the whole range would rank points by it.
                    let spread = (max - min) > RANGE_SLACK * max.abs().max(min.abs()).max(1.0);
                    let scaled = if spread {
                        (column[row] - min) / (max - min)
                    } else {
                        1.0
                    };
                    if test.weight >= 0.0 {
                        scaled * test.weight
                    } else {
                        (1.0 - scaled) * -test.weight
                    }
                })
                .sum();
            (order, QueryItem { position, score })
        })
        .collect();
    // Best first; equal scores keep generation order.
    items.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then(a.0.cmp(&b.0)));
    items.into_iter().map(|(_, item)| item).collect()
}

fn measure(
    world: &World,
    physics: Option<&Physics>,
    agent: Entity,
    nav_agent: usize,
    test: &TestKind,
    point: Vec3,
) -> Option<f32> {
    match test {
        TestKind::Distance { to } => {
            let (at, _) = place(world, agent, to)?;
            Some((point - at).length())
        }
        TestKind::LineOfSight {
            from,
            height,
            layers,
        } => {
            let (at, _) = place(world, agent, from)?;
            let Some(physics) = physics else {
                return Some(1.0);
            };
            let mask = if layers.is_empty() {
                LayerMask::ALL
            } else {
                let names: Vec<&str> = layers.iter().map(String::as_str).collect();
                physics.collision_layers().mask(&names)
            };
            let (eye, target) = (at + Vec3::Y * *height, point + Vec3::Y * *height);
            let offset = target - eye;
            let distance = offset.length();
            if distance <= f32::EPSILON {
                return Some(1.0);
            }
            let source = match from {
                QueryContext::Agent => Some(agent),
                QueryContext::Key(key) => {
                    match crate::blackboard::blackboard_get(world, agent, key) {
                        Some(BlackboardValue::Entity(bits)) if bits != 0 => {
                            Some(Entity::from_bits(bits))
                        }
                        _ => None,
                    }
                }
            };
            let blocked = physics
                .raycast_layers(eye, offset, distance, source, mask)
                .is_some();
            Some(if blocked { 0.0 } else { 1.0 })
        }
        TestKind::PathLength { from } => {
            let (at, _) = place(world, agent, from)?;
            path_length(world, nav_agent, at, point)
        }
        TestKind::Dot { from } => {
            let (at, forward) = place(world, agent, from)?;
            let to = (point - at).try_normalize()?;
            Some(forward.dot(to))
        }
    }
}

/// Loads `path` (relative to the asset directory) and runs it for `agent`.
pub fn query(world: &World, agent: Entity, path: &str) -> Result<Vec<QueryItem>, String> {
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let desc = QueryDesc::load(&root.join(path))?;
    Ok(run_query(world, agent, &desc))
}
