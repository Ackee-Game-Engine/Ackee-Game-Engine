//! Roads and the junctions between them (ABI 1.62, ADR 0162): a cross-section swept along a
//! path, and what holds it up or back.
//!
//! The *section* is the road from left to right as a line of points, each so far from the middle
//! and so high over it, with the material of the strip to the next one: lanes, kerbs, a ditch, a
//! railway's ballast or a canal's towpath are all sections. The path is a smooth curve through
//! the points given, and may bank.
//!
//! Each stretch stands in one of two ways. Near the ground it is solid: its sides go down into
//! the ground, which makes an embankment's wall, and where the ground beside it stands higher a
//! wall holds that back. Further over the ground than `bridge_above` it is a deck with an
//! underside, on supports down to the ground or the bed of the water.
//!
//! Everything here is in the terrain's own space, and nothing here changes the terrain.

use ackee_core::math::{Vec2, Vec3};

/// The most cross-sections a road has; a longer one's stand further apart.
const MAX_STATIONS: usize = 8192;
/// Metres between cross-sections where the road is straight, and the most it turns between two.
const STRIDE: f32 = 6.0;
const TURN: f32 = 0.07;
/// How far the sides go into the ground.
const ROOT: f32 = 0.4;
/// Ground this far over the road's edge is held back by a wall, which stands this far over it.
const HELD: f32 = 0.25;
const LIP: f32 = 0.15;
/// How thick that wall is.
const WALL: f32 = 0.4;
/// Steps along a junction's corner.
const CORNER: usize = 10;

/// A point of a road's section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionPoint {
    /// Metres to the right of the middle.
    pub offset: f32,
    /// Metres over the path.
    pub height: f32,
    /// The material of the strip from here to the next point.
    pub slot: u32,
}

/// A point the road goes through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadPoint {
    pub position: Vec3,
    /// How far its right side is turned up, in radians.
    pub bank: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoadShape {
    pub section: Vec<SectionPoint>,
    /// The material of sides, walls, underside and supports.
    pub structure: u32,
    /// How thick a deck is.
    pub deck: f32,
    /// Metres over the ground past which the road is a deck.
    pub bridge_above: f32,
    /// Metres under the ground past which the hill is left as it is: a tunnel's.
    pub buried_below: f32,
    /// Metres between supports; none at 0.
    pub support_spacing: f32,
    pub support_width: f32,
}

/// Triangles by material slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoadMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<Vec<u32>>,
}

impl RoadMesh {
    /// Adds a quad facing the side its corners go round anticlockwise from.
    fn quad(&mut self, slot: u32, corners: [Vec3; 4], uvs: [Vec2; 4]) {
        let [a, b, c, d] = corners;
        // The longer pair of sides, so a quad that comes to a point has a normal.
        let normal = ((b - a).cross(d - a) + (d - c).cross(b - c)).normalize_or_zero();
        if normal == Vec3::ZERO {
            return;
        }
        let first = self.positions.len() as u32;
        self.positions.extend(corners);
        self.normals.extend([normal; 4]);
        self.uvs.extend(uvs);
        self.slot(slot)
            .extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    /// A quad whose texture is in metres along its first side and up its second.
    fn face(&mut self, slot: u32, corners: [Vec3; 4], along: f32) {
        let [a, b, c, d] = corners;
        let (wide, left, right) = (a.distance(b), a.distance(d), b.distance(c));
        let uvs = [
            Vec2::new(along, left),
            Vec2::new(along + wide, right),
            Vec2::new(along + wide, 0.0),
            Vec2::new(along, 0.0),
        ];
        self.quad(slot, corners, uvs);
    }

    fn slot(&mut self, slot: u32) -> &mut Vec<u32> {
        let slot = slot as usize;
        if self.indices.len() <= slot {
            self.indices.resize(slot + 1, Vec::new());
        }
        &mut self.indices[slot]
    }

    /// Moves it so `anchor` is its origin.
    fn about(&mut self, anchor: Vec3) {
        self.positions.iter_mut().for_each(|p| *p -= anchor);
    }
}

/// An end of a road, as a junction takes it up.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadEnd {
    pub middle: Vec3,
    /// The way out of the road, level.
    pub heading: Vec3,
    /// The section's points, left to right of someone leaving the road by this end.
    pub edge: Vec<Vec3>,
    /// The slot of each strip between them.
    pub slots: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoadPlan {
    pub mesh: RoadMesh,
    /// Where the mesh's origin is.
    pub anchor: Vec3,
    pub length: f32,
    pub width: f32,
    /// Metres of it that are decks.
    pub raised: f32,
    /// The steepest it climbs, as a rise over a run.
    pub grade: f32,
    pub ends: [RoadEnd; 2],
}

/// Why a road cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadError {
    /// Fewer than two points apart from each other, or a number that is not finite.
    Path,
    /// Fewer than two points to the section, or not from left to right.
    Section,
    /// It bends within its own width.
    TooTight,
}

impl std::fmt::Display for RoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Path => "its path needs two points apart from each other",
            Self::Section => "its section needs two points, from left to right",
            Self::TooTight => "it bends more tightly than it is wide",
        })
    }
}

/// A cross-section of the path.
#[derive(Debug, Clone, Copy)]
struct Station {
    at: Vec3,
    bank: f32,
    heading: Vec3,
    /// Metres along the path.
    along: f32,
}

/// A road's line `offset` metres to the right of its middle, `height` over its path there, from
/// its first point to its last.
pub fn line(points: &[RoadPoint], offset: f32, height: f32) -> Vec<Vec3> {
    let p = SectionPoint {
        offset,
        height,
        slot: 0,
    };
    (curve(points).unwrap_or_default().iter())
        .map(|station| station.place(p))
        .collect()
}

impl Station {
    fn place(&self, p: SectionPoint) -> Vec3 {
        let right = Vec3::new(-self.heading.z, 0.0, self.heading.x);
        let (sin, cos) = (libm::sinf(self.bank), libm::cosf(self.bank));
        self.at
            + right * (p.offset * cos - p.height * sin)
            + Vec3::Y * (p.offset * sin + p.height * cos)
    }
}

/// The curve through the points: each stretch a Hermite curve whose ends head the way their
/// neighbours lie, no faster than the shorter side allows, so it never overshoots a bend.
fn curve(points: &[RoadPoint]) -> Option<Vec<Station>> {
    let finite = |p: &RoadPoint| p.position.is_finite() && p.bank.is_finite();
    if !points.iter().all(finite) {
        return None;
    }
    let level = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let mut path: Vec<RoadPoint> = Vec::new();
    for p in points {
        if (path.last()).is_none_or(|last| level(p.position - last.position).length() > 0.05) {
            path.push(*p);
        }
    }
    if path.len() < 2 {
        return None;
    }
    let reach: Vec<f32> = (path.windows(2))
        .map(|w| level(w[1].position - w[0].position).length())
        .collect();
    // The slope of the curve at each point, a metre along it.
    let slope = |i: usize| -> Vec3 {
        let chord = |i: usize| (path[i + 1].position - path[i].position) / reach[i];
        match i {
            0 => chord(0),
            i if i == path.len() - 1 => chord(i - 1),
            i => (chord(i - 1) * reach[i] + chord(i) * reach[i - 1]) / (reach[i - 1] + reach[i]),
        }
    };
    let total: f32 = reach.iter().sum();
    let stride = STRIDE.max(total / (MAX_STATIONS / 4) as f32);
    let mut out: Vec<Station> = Vec::new();
    for (i, pair) in path.windows(2).enumerate() {
        let (a, b, long) = (pair[0], pair[1], reach[i]);
        let (ma, mb) = (slope(i) * long, slope(i + 1) * long);
        let bend = {
            let (u, v) = (level(ma).normalize_or_zero(), level(mb).normalize_or_zero());
            let c = level(b.position - a.position) / long;
            libm::acosf(u.dot(c).clamp(-1.0, 1.0)) + libm::acosf(v.dot(c).clamp(-1.0, 1.0))
        };
        let steps = ((long / stride).ceil() as usize)
            .max((bend * 2.0 / TURN).ceil() as usize)
            .clamp(1, 256);
        let first = usize::from(i > 0);
        for step in first..=steps {
            let t = step as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let at = a.position * (2.0 * t3 - 3.0 * t2 + 1.0)
                + ma * (t3 - 2.0 * t2 + t)
                + b.position * (3.0 * t2 - 2.0 * t3)
                + mb * (t3 - t2);
            let heading = a.position * (6.0 * t2 - 6.0 * t)
                + ma * (3.0 * t2 - 4.0 * t + 1.0)
                + b.position * (6.0 * t - 6.0 * t2)
                + mb * (3.0 * t2 - 2.0 * t);
            out.push(Station {
                at,
                bank: a.bank + (b.bank - a.bank) * (3.0 * t2 - 2.0 * t3),
                heading: level(heading).try_normalize()?,
                along: 0.0,
            });
        }
    }
    // A straight stretch of many points needs only its ends.
    while out.len() > MAX_STATIONS {
        let last = out.len() - 1;
        let mut i = 0;
        out.retain(|_| {
            i += 1;
            (i - 1) % 2 == 0 || i - 1 == last
        });
    }
    for i in 1..out.len() {
        out[i].along = out[i - 1].along + out[i].at.distance(out[i - 1].at);
    }
    Some(out)
}

/// How far under a road its bed is levelled.
const BED: f32 = 0.1;

/// The paths along which the ground is levelled for a road, at the height it gets: the whole
/// road but for its decks and where it is deep under a hill.
pub fn beds(
    points: &[RoadPoint],
    shape: &RoadShape,
    mut ground: impl FnMut(f32, f32) -> Option<f32>,
) -> Vec<Vec<Vec3>> {
    let lowest = (shape.section.iter())
        .map(|p| p.height)
        .fold(f32::INFINITY, f32::min);
    let mut out: Vec<Vec<Vec3>> = vec![Vec::new()];
    for s in curve(points).unwrap_or_default() {
        let bed = s.at + Vec3::Y * (lowest - BED);
        let near = ground(s.at.x, s.at.z)
            .is_some_and(|g| bed.y - g <= shape.bridge_above && g - s.at.y <= shape.buried_below);
        match (near, out.last_mut()) {
            (true, Some(run)) => run.push(bed),
            (false, Some(run)) if !run.is_empty() => out.push(Vec::new()),
            _ => {}
        }
    }
    out.retain(|run| !run.is_empty());
    out
}

/// Plans a road through `points` over ground whose height `ground` knows.
pub fn plan(
    points: &[RoadPoint],
    shape: &RoadShape,
    mut ground: impl FnMut(f32, f32) -> Option<f32>,
) -> Result<RoadPlan, RoadError> {
    let section = &shape.section;
    let sound = section.len() >= 2
        && (section.iter()).all(|p| p.offset.is_finite() && p.height.is_finite())
        && section.windows(2).all(|w| w[1].offset >= w[0].offset)
        && section[section.len() - 1].offset > section[0].offset;
    if !sound {
        return Err(RoadError::Section);
    }
    let stations = curve(points).ok_or(RoadError::Path)?;
    let (first, last) = (section[0], section[section.len() - 1]);
    let rows: Vec<Vec<Vec3>> = (stations.iter())
        .map(|s| section.iter().map(|p| s.place(*p)).collect())
        .collect();
    for (pair, s) in rows.windows(2).zip(&stations) {
        for side in [0, section.len() - 1] {
            if (pair[1][side] - pair[0][side]).dot(s.heading) <= 0.0 {
                return Err(RoadError::TooTight);
            }
        }
    }
    let lowest = section
        .iter()
        .map(|p| p.height)
        .fold(f32::INFINITY, f32::min);
    let deck = shape.deck.max(0.05);
    let under = |s: &Station, offset: f32| {
        s.place(SectionPoint {
            offset,
            height: lowest - deck,
            slot: 0,
        })
    };
    // Whether the road is a deck at each station: over ground that is far below all of it, or
    // over none.
    let raised: Vec<bool> = (stations.iter())
        .map(|s| {
            [
                first.offset,
                0.5 * (first.offset + last.offset),
                last.offset,
            ]
            .into_iter()
            .all(|offset| {
                let p = s.place(SectionPoint {
                    offset,
                    height: lowest,
                    slot: 0,
                });
                ground(p.x, p.z).is_none_or(|g| p.y - g > shape.bridge_above)
            })
        })
        .collect();
    let anchor = stations[stations.len() / 2].at;
    let mut mesh = RoadMesh::default();
    let mut decks = 0.0;
    let mut since = shape.support_spacing * 0.5;
    for i in 0..stations.len() - 1 {
        let (s, t) = (&stations[i], &stations[i + 1]);
        let (a, b) = (&rows[i], &rows[i + 1]);
        for j in 0..section.len() - 1 {
            let (u, v) = (section[j].offset, section[j + 1].offset);
            let corners = [a[j], a[j + 1], b[j + 1], b[j]];
            let uvs = [
                Vec2::new(u, s.along),
                Vec2::new(v, s.along),
                Vec2::new(v, t.along),
                Vec2::new(u, t.along),
            ];
            mesh.quad(section[j].slot, corners, uvs);
        }
        let long = t.along - s.along;
        let bridge = raised[i] && raised[i + 1];
        for (right, j, offset) in [
            (false, 0, first.offset),
            (true, section.len() - 1, last.offset),
        ] {
            let (top0, top1) = (a[j], b[j]);
            let out = (top0 - a[section.len() - 1 - j]).normalize_or_zero();
            let (low0, low1) = (under(s, offset), under(t, offset));
            let foot = |low: Vec3, ground: Option<f32>| match (bridge, ground) {
                (false, Some(g)) => low.with_y(low.y.min(g - ROOT)),
                _ => low,
            };
            let (g0, g1) = (ground(top0.x, top0.z), ground(top1.x, top1.z));
            let (low0, low1) = (foot(low0, g0), foot(low1, g1));
            let corners = match right {
                true => [top1, top0, low0, low1],
                false => [top0, top1, low1, low0],
            };
            // Seen from outside, anticlockwise.
            mesh.face(
                shape.structure,
                [corners[3], corners[2], corners[1], corners[0]],
                s.along,
            );
            let buried =
                |s: &Station, g: Option<f32>| g.is_some_and(|g| g - s.at.y > shape.buried_below);
            if bridge || buried(s, ground(s.at.x, s.at.z)) || buried(t, ground(t.at.x, t.at.z)) {
                continue;
            }
            // Ground beside it that stands higher is held back.
            let mut beside = |top: Vec3| {
                let steps = [0.5, 1.5, 3.0].map(|d| {
                    let p = top + out * (WALL + d);
                    ground(p.x, p.z).unwrap_or(f32::NEG_INFINITY)
                });
                steps.into_iter().fold(f32::NEG_INFINITY, f32::max)
            };
            let (h0, h1) = (beside(top0), beside(top1));
            if h0 - top0.y < HELD && h1 - top1.y < HELD {
                continue;
            }
            let (up0, up1) = (
                top0.with_y((h0 + LIP).max(top0.y)),
                top1.with_y((h1 + LIP).max(top1.y)),
            );
            let (back0, back1) = (up0 + out.with_y(0.0) * WALL, up1 + out.with_y(0.0) * WALL);
            let (front, top) = match right {
                true => ([top0, top1, up1, up0], [up0, up1, back1, back0]),
                false => ([top1, top0, up0, up1], [up1, up0, back0, back1]),
            };
            let down = |p: Vec3, by: f32| p - Vec3::Y * by;
            let back = match right {
                true => [
                    down(back1, LIP + ROOT),
                    down(back0, LIP + ROOT),
                    back0,
                    back1,
                ],
                false => [
                    down(back0, LIP + ROOT),
                    down(back1, LIP + ROOT),
                    back1,
                    back0,
                ],
            };
            for corners in [front, top, back] {
                let turned = [corners[1], corners[0], corners[3], corners[2]];
                mesh.face(shape.structure, turned, s.along);
            }
        }
        if bridge {
            decks += long;
            let (l0, r0) = (under(s, first.offset), under(s, last.offset));
            let (l1, r1) = (under(t, first.offset), under(t, last.offset));
            mesh.face(shape.structure, [r0, l0, l1, r1], 0.0);
            while shape.support_spacing > 0.0 && since <= long {
                let p = since / long;
                let at = Station {
                    at: s.at.lerp(t.at, p),
                    bank: s.bank + (t.bank - s.bank) * p,
                    heading: s.heading.lerp(t.heading, p).normalize_or_zero(),
                    along: s.along + since,
                };
                let wide = last.offset - first.offset;
                let columns = (wide / 12.0).ceil().max(1.0) as usize;
                for column in 0..columns {
                    let offset = first.offset + wide * (column as f32 + 0.5) / columns as f32;
                    let head = under(&at, offset);
                    if let Some(g) = ground(head.x, head.z) {
                        support(&mut mesh, shape, head, at.heading, g - ROOT);
                    }
                }
                since += shape.support_spacing;
            }
            since -= long;
        } else {
            since = shape.support_spacing * 0.5;
        }
        // Where a deck meets solid road, and at both ends, the road is closed across.
        let solid = |i: usize| !(raised[i] && raised.get(i + 1).copied().unwrap_or(true));
        let close = |mesh: &mut RoadMesh, at: usize, forward: bool, ground: Option<f32>| {
            let s = &stations[at];
            let low = ground.map_or(f32::INFINITY, |g| g - ROOT);
            for j in 0..section.len() - 1 {
                let foot = |p: Vec3, offset: f32| {
                    let under = under(s, offset);
                    Vec3::new(p.x, under.y.min(low), p.z)
                };
                let (l, r) = (rows[at][j], rows[at][j + 1]);
                let (dl, dr) = (foot(l, section[j].offset), foot(r, section[j + 1].offset));
                let corners = match forward {
                    true => [dr, dl, l, r],
                    false => [dl, dr, r, l],
                };
                mesh.face(shape.structure, corners, section[j].offset);
            }
        };
        let under_it = |ground: &mut dyn FnMut(f32, f32) -> Option<f32>, s: &Station| {
            [first.offset, last.offset]
                .into_iter()
                .filter_map(|offset| {
                    let p = s.place(SectionPoint {
                        offset,
                        height: 0.0,
                        slot: 0,
                    });
                    ground(p.x, p.z)
                })
                .reduce(f32::min)
        };
        if i == 0 {
            let g = if solid(0) {
                under_it(&mut ground, s)
            } else {
                None
            };
            close(&mut mesh, 0, false, g);
        } else {
            let before = !(raised[i - 1] && raised[i]);
            if before != !bridge {
                let g = under_it(&mut ground, s);
                close(&mut mesh, i, before, g);
            }
        }
        if i + 2 == stations.len() {
            let g = if bridge {
                None
            } else {
                under_it(&mut ground, t)
            };
            close(&mut mesh, i + 1, true, g);
        }
    }
    mesh.about(anchor);
    let end = |at: usize, heading: Vec3, turned: bool| {
        let mut edge = rows[at].clone();
        let mut slots: Vec<u32> = section[..section.len() - 1]
            .iter()
            .map(|p| p.slot)
            .collect();
        if turned {
            edge.reverse();
            slots.reverse();
        }
        RoadEnd {
            middle: stations[at].at,
            heading,
            edge,
            slots,
        }
    };
    let n = stations.len() - 1;
    let grade = (stations.windows(2))
        .map(|w| {
            let run = Vec2::new(w[1].at.x - w[0].at.x, w[1].at.z - w[0].at.z).length();
            ((w[1].at.y - w[0].at.y) / run.max(1e-6)).abs()
        })
        .fold(0.0, f32::max);
    Ok(RoadPlan {
        anchor,
        length: stations[n].along,
        width: last.offset - first.offset,
        raised: decks,
        grade,
        ends: [
            end(0, -stations[0].heading, true),
            end(n, stations[n].heading, false),
        ],
        mesh,
    })
}

/// A column from `head`, the middle of its top, down to `foot`.
fn support(mesh: &mut RoadMesh, shape: &RoadShape, head: Vec3, heading: Vec3, foot: f32) {
    let half = shape.support_width.max(0.05) * 0.5;
    if foot >= head.y {
        return;
    }
    let (f, r) = (heading * half, Vec3::new(-heading.z, 0.0, heading.x) * half);
    let ring = [-r - f, r - f, r + f, -r + f];
    for i in 0..4 {
        let (a, b) = (head + ring[i], head + ring[(i + 1) % 4]);
        // A little into the deck, which may slope.
        let (up_a, up_b) = (a + Vec3::Y * 0.05, b + Vec3::Y * 0.05);
        mesh.face(
            shape.structure,
            [a.with_y(foot), b.with_y(foot), up_b, up_a],
            0.0,
        );
    }
}

/// A junction's materials, by slot.
pub const SLOT_SURFACE: u32 = 0;
pub const SLOT_EDGE: u32 = 1;
pub const SLOT_LINE: u32 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct JunctionPlan {
    pub mesh: RoadMesh,
    pub anchor: Vec3,
    /// Metres from the anchor to the furthest of it, in plan.
    pub reach: f32,
}

/// Joins ends of roads that head into the gap between them. `surface` is the slot of the strips
/// traffic runs on, which the junction paves across; the strips outside those, kerbs and paths,
/// go round its corners. `line` is how wide the stop line across each road's mouth is; none at
/// 0. `None` for fewer than two ends, and for a road with no such strip.
pub fn junction(
    ends: &[RoadEnd],
    surface: u32,
    line: f32,
    mut ground: impl FnMut(f32, f32) -> Option<f32>,
) -> Option<JunctionPlan> {
    if ends.len() < 2 {
        return None;
    }
    let middle = ends.iter().map(|e| e.middle).sum::<Vec3>() / ends.len() as f32;
    /// A road's mouth: its two kerb points and what is outside each, from the kerb out.
    struct Mouth {
        angle: f32,
        heading: Vec3,
        left: Vec<Vec3>,
        right: Vec<Vec3>,
    }
    let mut mouths = Vec::new();
    for end in ends {
        let from = end.slots.iter().position(|s| *s == surface)?;
        let to = end.slots.iter().rposition(|s| *s == surface)? + 1;
        let out = end.middle - middle;
        mouths.push(Mouth {
            angle: libm::atan2f(out.z, out.x),
            heading: end.heading,
            left: end.edge[..=from].iter().rev().copied().collect(),
            right: end.edge[to..].to_vec(),
        });
    }
    mouths.sort_by(|a, b| a.angle.total_cmp(&b.angle));
    let mut mesh = RoadMesh::default();
    let mut rim: Vec<Vec3> = Vec::new();
    let mut outline: Vec<Vec<Vec3>> = Vec::new();
    for (i, mouth) in mouths.iter().enumerate() {
        let next = &mouths[(i + 1) % mouths.len()];
        // Facing in, a road's left is on the side of the next by angle; that one's right meets
        // it.
        let strips = mouth.left.len().max(next.right.len());
        let point = |side: &[Vec3], k: usize| side[k.min(side.len() - 1)];
        let curves: Vec<Vec<Vec3>> = (0..strips)
            .map(|k| {
                let (a, b) = (point(&mouth.left, k), point(&next.right, k));
                let bend = meet(a, mouth.heading, b, next.heading);
                (0..=CORNER)
                    .map(|step| {
                        let t = step as f32 / CORNER as f32;
                        let u = 1.0 - t;
                        a * (u * u) + bend * (2.0 * u * t) + b * (t * t)
                    })
                    .collect()
            })
            .collect();
        rim.push(mouth.right[0]);
        rim.extend(&curves[0]);
        for pair in curves.windows(2) {
            let mut along = 0.0;
            for s in 0..CORNER {
                let long = pair[0][s].distance(pair[0][s + 1]);
                let corners = [pair[0][s], pair[0][s + 1], pair[1][s + 1], pair[1][s]];
                upward(&mut mesh, SLOT_EDGE, corners, along, long);
                along += long;
            }
        }
        outline.extend(curves.last().cloned());
        if line > 0.0 {
            let (l, r) = (mouth.left[0], mouth.right[0]);
            // Only across the side that drives into the junction would need the rule of the
            // road, which is the game's: the whole mouth is marked.
            let (back, lift) = (mouth.heading * line, Vec3::Y * 0.02);
            let corners = [l, r, r + back, l + back].map(|p| p + lift);
            upward(&mut mesh, SLOT_LINE, corners, 0.0, line);
        }
    }
    // The paving, from a point all of it is in sight of in any junction of roads that head in.
    let centre = rim.iter().copied().sum::<Vec3>() / rim.len() as f32;
    for (i, a) in rim.iter().enumerate() {
        let b = rim[(i + 1) % rim.len()];
        let (a, b) = match (*a - centre).cross(b - centre).y >= 0.0 {
            true => (*a, b),
            false => (b, *a),
        };
        let normal = (a - centre).cross(b - centre).normalize_or_zero();
        if normal == Vec3::ZERO {
            continue;
        }
        let first = mesh.positions.len() as u32;
        mesh.positions.extend([centre, a, b]);
        mesh.normals.extend([normal; 3]);
        mesh.uvs
            .extend([centre, a, b].map(|p| Vec2::new(p.x - centre.x, p.z - centre.z)));
        mesh.slot(SLOT_SURFACE)
            .extend([first, first + 1, first + 2]);
    }
    // Its sides, down into the ground.
    for curve in &outline {
        for pair in curve.windows(2) {
            let foot =
                |p: Vec3, g: Option<f32>| p.with_y((p.y - 0.3).min(g.map_or(p.y, |g| g - ROOT)));
            let (a, b) = (pair[0], pair[1]);
            let (fa, fb) = (foot(a, ground(a.x, a.z)), foot(b, ground(b.x, b.z)));
            let out = ((a + b) * 0.5 - centre).with_y(0.0);
            let corners = match (b - a).cross(Vec3::Y).dot(out) >= 0.0 {
                true => [fa, fb, b, a],
                false => [fb, fa, a, b],
            };
            mesh.face(SLOT_EDGE, corners, 0.0);
        }
    }
    let reach = (outline.iter().flatten())
        .map(|p| (*p - centre).with_y(0.0).length())
        .fold(0.0, f32::max);
    mesh.about(centre);
    Some(JunctionPlan {
        mesh,
        anchor: centre,
        reach,
    })
}

/// A quad that faces up whichever way round it is given.
fn upward(mesh: &mut RoadMesh, slot: u32, corners: [Vec3; 4], along: f32, long: f32) {
    let [a, b, c, d] = corners;
    let wide = a.distance(d);
    let uvs = [
        Vec2::new(0.0, along),
        Vec2::new(0.0, along + long),
        Vec2::new(wide, along + long),
        Vec2::new(wide, along),
    ];
    if (b - a).cross(d - a).y + (d - c).cross(b - c).y >= 0.0 {
        mesh.quad(slot, [a, b, c, d], uvs);
    } else {
        mesh.quad(slot, [d, c, b, a], [uvs[3], uvs[2], uvs[1], uvs[0]]);
    }
}

/// Where a kerb carried on from `a` along `p` meets one from `b` along `q`; between them where
/// they do not, as for two roads in line.
fn meet(a: Vec3, p: Vec3, b: Vec3, q: Vec3) -> Vec3 {
    let between = (a + b) * 0.5;
    let cross = p.x * q.z - p.z * q.x;
    if cross.abs() < 0.05 {
        return between;
    }
    let (dx, dz) = (b.x - a.x, b.z - a.z);
    let t = (dx * q.z - dz * q.x) / cross;
    let u = (dx * p.z - dz * p.x) / cross;
    let far = Vec2::new(dx, dz).length() * 2.0;
    if !(0.0..=far).contains(&t) || !(0.0..=far).contains(&u) {
        return between;
    }
    (a + p * t).with_y(between.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, z: f32) -> RoadPoint {
        RoadPoint {
            position: Vec3::new(x, y, z),
            bank: 0.0,
        }
    }

    /// Two lanes between raised paths.
    fn street() -> RoadShape {
        let point = |offset, height, slot| SectionPoint {
            offset,
            height,
            slot,
        };
        RoadShape {
            section: vec![
                point(-6.0, 0.15, 1),
                point(-4.0, 0.15, 1),
                point(-4.0, 0.0, 0),
                point(4.0, 0.0, 1),
                point(4.0, 0.15, 1),
                point(6.0, 0.15, 0),
            ],
            structure: 2,
            deck: 0.8,
            bridge_above: 3.0,
            buried_below: 8.0,
            support_spacing: 20.0,
            support_width: 1.5,
        }
    }

    fn triangles(mesh: &RoadMesh) -> impl Iterator<Item = (usize, [Vec3; 3], Vec3)> + '_ {
        mesh.indices
            .iter()
            .enumerate()
            .flat_map(move |(slot, run)| {
                run.chunks(3).map(move |t| {
                    let p = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize]);
                    (slot, p, mesh.normals[t[0] as usize])
                })
            })
    }

    /// Every triangle faces the way its normal says, and the paving faces up.
    fn is_sound(mesh: &RoadMesh) {
        for (slot, [a, b, c], n) in triangles(mesh) {
            let face = (b - a).cross(c - a);
            assert!(face.dot(n) >= -1e-3, "slot {slot}: {a} {b} {c}, {n}");
            if slot == 0 {
                assert!(n.y > 0.5, "the surface faces {n}");
            }
        }
        assert!(mesh.positions.iter().all(|p| p.is_finite()));
    }

    #[test]
    fn a_street_on_flat_ground_has_its_width_and_no_deck() {
        let road = plan(
            &[at(0.0, 10.0, 0.0), at(0.0, 10.0, -100.0)],
            &street(),
            |_, _| Some(10.0),
        )
        .unwrap();
        is_sound(&road.mesh);
        assert_eq!((road.width, road.raised), (12.0, 0.0));
        assert!((road.length - 100.0).abs() < 0.01);
        let surface: f32 = triangles(&road.mesh)
            .filter(|(slot, ..)| *slot == 0)
            .map(|(_, [a, b, c], _)| (b - a).cross(c - a).length() * 0.5)
            .sum();
        assert!(
            (surface - 800.0).abs() < 1.0,
            "{surface} square metres of lanes"
        );
        // Leaving by the far end, heading -Z, the left is at -X.
        assert_eq!(road.ends[1].heading, Vec3::NEG_Z);
        assert!(road.ends[1].edge[0].x < -5.9);
        assert_eq!(road.ends[0].heading, Vec3::Z);
        assert!(road.ends[0].edge[0].x > 5.9);
    }

    #[test]
    fn a_road_over_a_valley_is_a_deck_on_supports_to_the_bed() {
        let valley = |_: f32, z: f32| {
            Some(if (-140.0..-60.0).contains(&z) {
                -12.0
            } else {
                0.0
            })
        };
        let path = [at(0.0, 0.05, 0.0), at(0.0, 0.05, -200.0)];
        let road = plan(&path, &street(), valley).unwrap();
        is_sound(&road.mesh);
        assert!((60.0..82.0).contains(&road.raised), "{}", road.raised);
        let lowest = (road.mesh.positions.iter())
            .map(|p| p.y + road.anchor.y)
            .fold(f32::INFINITY, f32::min);
        assert!((lowest + 12.0 + ROOT).abs() < 0.01, "{lowest}");
        // Under the deck it is open: nothing crosses the valley between supports.
        let open = triangles(&road.mesh).all(|(_, t, _)| {
            let t = t.map(|p| p + road.anchor);
            let low = t.iter().all(|p| p.y < -3.0);
            let wide = (t[0].z - t[1].z).abs().max((t[1].z - t[2].z).abs());
            !(low && wide > 2.0)
        });
        assert!(open);
    }

    #[test]
    fn a_road_cut_into_a_slope_has_a_wall_on_the_high_side_only() {
        // Level across the road and a metre past it, then up on the right.
        let slope = |x: f32, _: f32| Some(if x > 7.0 { 5.0 } else { 0.0 });
        let road = plan(&[at(0.0, 0.0, 0.0), at(0.0, 0.0, -60.0)], &street(), slope).unwrap();
        is_sound(&road.mesh);
        let highest = |side: f32| {
            (road.mesh.positions.iter())
                .filter(|p| (p.x + road.anchor.x) * side > 5.9)
                .map(|p| p.y)
                .fold(f32::NEG_INFINITY, f32::max)
        };
        assert!((highest(1.0) - 5.0 - LIP).abs() < 0.01, "{}", highest(1.0));
        assert!(highest(-1.0) < 0.2, "{}", highest(-1.0));
        // The wall faces the road.
        let faces_in =
            triangles(&road.mesh).any(|(_, t, n)| n.x < -0.9 && t.iter().any(|p| p.y > 4.0));
        assert!(faces_in);
    }

    #[test]
    fn a_road_is_bedded_where_it_is_near_the_ground() {
        // A hill 20 m over the road from 60 to 100 m along it, and a valley from 140 to 180.
        let land = |_: f32, z: f32| {
            Some(match -z {
                60.0..100.0 => 20.0,
                140.0..180.0 => -10.0,
                _ => 1.0,
            })
        };
        let path = [at(0.0, 0.5, 0.0), at(0.0, 0.5, -240.0)];
        let beds = beds(&path, &street(), land);
        assert_eq!(beds.len(), 3, "{beds:?}");
        assert!(beds.iter().flatten().all(|p| (p.y - 0.4).abs() < 1e-4));
        assert!(beds[0].iter().all(|p| p.z > -60.0));
        // The hill over it is not walled in.
        let road = plan(&path, &street(), land).unwrap();
        let highest = (road.mesh.positions.iter())
            .map(|p| p.y + road.anchor.y)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(highest < 2.0, "{highest}");
    }

    #[test]
    fn it_banks_bends_and_refuses_a_bend_inside_its_width() {
        let banked = [at(0.0, 0.0, 0.0), at(0.0, 0.0, -50.0)].map(|p| RoadPoint { bank: 0.2, ..p });
        let road = plan(&banked, &street(), |_, _| Some(0.0)).unwrap();
        let (left, right) = (road.ends[1].edge[0], *road.ends[1].edge.last().unwrap());
        assert!(right.y - left.y > 2.0, "{left} {right}");

        let bend: Vec<RoadPoint> = (0..=8)
            .map(|i| {
                let a = i as f32 / 8.0 * std::f32::consts::FRAC_PI_2;
                at(40.0 - 40.0 * a.cos(), 0.0, -40.0 * a.sin())
            })
            .collect();
        let road = plan(&bend, &street(), |_, _| Some(0.0)).unwrap();
        is_sound(&road.mesh);
        assert!((road.length - 62.83).abs() < 0.2, "{}", road.length);

        let hairpin = [at(0.0, 0.0, 0.0), at(0.0, 0.0, -20.0), at(3.0, 0.0, 0.0)];
        let refused = plan(&hairpin, &street(), |_, _| Some(0.0));
        assert_eq!(refused.unwrap_err(), RoadError::TooTight);
        let nowhere = plan(&[at(0.0, 0.0, 0.0); 2], &street(), |_, _| Some(0.0));
        assert_eq!(nowhere.unwrap_err(), RoadError::Path);
    }

    /// Roads 12 m from the middle out to 60 m, at these angles in degrees.
    fn star(angles: &[f32], from: f32) -> Vec<RoadEnd> {
        (angles.iter())
            .map(|degrees| {
                let a = degrees.to_radians();
                let p = |r: f32| at(r * a.cos(), 0.0, r * a.sin());
                let road = plan(&[p(60.0), p(from)], &street(), |_, _| Some(-0.05)).unwrap();
                road.ends[1].clone()
            })
            .collect()
    }

    #[test]
    fn roads_of_any_angle_join_without_a_gap() {
        for angles in [
            vec![0.0, 90.0, 180.0, 270.0],
            vec![10.0, 130.0, 200.0],
            vec![0.0, 180.0],
            vec![0.0, 70.0, 150.0, 215.0, 290.0],
        ] {
            let ends = star(&angles, 16.0);
            let plan = junction(&ends, 0, 0.3, |_, _| Some(-0.05)).unwrap();
            is_sound(&plan.mesh);
            assert!(plan.reach > 12.0);
            // Each road's lanes meet paving at both kerbs, and the middle is paved.
            let paved = |p: Vec3| {
                triangles(&plan.mesh).any(|(slot, t, _)| {
                    let t = t.map(|q| q + plan.anchor);
                    slot == 0 && inside(p, t)
                })
            };
            for end in &ends {
                for share in [0.05, 0.5, 0.95] {
                    let p = end.edge[2].lerp(end.edge[3], share) + end.heading * 0.05;
                    assert!(paved(p), "{angles:?}: {p} is not paved");
                }
            }
            assert!(paved(Vec3::ZERO), "{angles:?}");
        }
        assert!(junction(&star(&[0.0], 12.0), 0, 0.0, |_, _| None).is_none());
        assert!(junction(&star(&[0.0, 90.0], 12.0), 9, 0.0, |_, _| None).is_none());
    }

    fn inside(p: Vec3, [a, b, c]: [Vec3; 3]) -> bool {
        let side = |a: Vec3, b: Vec3| (b.x - a.x) * (p.z - a.z) - (b.z - a.z) * (p.x - a.x);
        let s = [side(a, b), side(b, c), side(c, a)];
        s.iter().all(|v| *v >= -1e-3) || s.iter().all(|v| *v <= 1e-3)
    }
}
