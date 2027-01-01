//! Lanes and how they join.

use std::collections::HashMap;

use ackee_core::math::Vec3;

/// A lane's name for as long as the graph lives. Never used twice, so a lane that has gone is
/// not mistaken for a later one.
pub type LaneId = u32;
/// No lane.
pub const NO_LANE: LaneId = 0;

/// Metres along a side of the cells lanes are looked up by.
const CELL: f32 = 32.0;
/// The most points in a lane, and the shortest lane, in metres.
const MAX_POINTS: usize = 4096;
const SHORTEST: f32 = 0.05;
/// The most lanes a graph has had at once and ever.
const MAX_LANES: usize = 1 << 22;
/// Lane ends this near each other are one place.
const TOUCHING: f32 = 0.5;
/// Lanes further apart than this in height pass over each other.
const HEADROOM: f32 = 3.0;

/// What a lane is made from.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneDesc {
    /// The middle of the lane, in the order it is driven.
    pub points: Vec<Vec3>,
    pub width: f32,
    /// Metres a second drivers keep to.
    pub speed: f32,
    /// Who may use it, as bits a game gives its own meaning.
    pub kinds: u32,
    /// Who goes first where lanes cross: the greater.
    pub priority: i32,
}

/// A lane of a [`LaneGraph`].
#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub desc: LaneDesc,
    /// Metres from the start to each point.
    along: Vec<f32>,
    /// The lanes its end leads into.
    pub next: Vec<LaneId>,
    /// The lanes whose ends lead into it.
    pub before: Vec<LaneId>,
    /// The lanes beside it that go the same way.
    pub beside: [LaneId; 2],
    /// Whether it was made by [`LaneGraph::connect`], to cross a junction.
    pub connector: bool,
    /// Whether drivers may enter it: a red light, a raised barrier or works close it.
    pub open: bool,
    /// The connectors that cross it or end where it does.
    pub crossing: Vec<LaneId>,
    /// For each of them, the metres along this lane past which it is clear of that one.
    clear_of: Vec<f32>,
}

impl Lane {
    /// The metres along this connector past which it is clear of `other`, which it crosses.
    pub(crate) fn clear_of(&self, other: LaneId) -> f32 {
        (self.crossing.iter().position(|&l| l == other)).map_or(0.0, |i| self.clear_of[i])
    }

    pub fn length(&self) -> f32 {
        self.along.last().copied().unwrap_or(0.0)
    }

    fn start(&self) -> Vec3 {
        self.desc.points[0]
    }

    fn end(&self) -> Vec3 {
        self.desc.points[self.desc.points.len() - 1]
    }

    /// The position and the way it faces, `distance` metres from its start.
    pub fn at(&self, distance: f32) -> (Vec3, Vec3) {
        let points = &self.desc.points;
        let distance = distance.clamp(0.0, self.length());
        let i = (self.along.partition_point(|&a| a <= distance)).clamp(1, points.len() - 1);
        let (a, b) = (points[i - 1], points[i]);
        let span = self.along[i] - self.along[i - 1];
        let t = (distance - self.along[i - 1]) / span;
        (a.lerp(b, t), (b - a) / span)
    }

    /// The place on it nearest `point`, and how far away that is.
    fn nearest(&self, point: Vec3) -> (f32, f32) {
        let mut best = (0.0, f32::INFINITY);
        for (i, pair) in self.desc.points.windows(2).enumerate() {
            let way = pair[1] - pair[0];
            let t = ((point - pair[0]).dot(way) / way.length_squared()).clamp(0.0, 1.0);
            let away = point.distance(pair[0] + way * t);
            if away < best.1 {
                best = (
                    self.along[i] + (self.along[i + 1] - self.along[i]) * t,
                    away,
                );
            }
        }
        best
    }
}

/// A place on a lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub lane: LaneId,
    /// Metres from the lane's start.
    pub distance: f32,
}

/// One-way lanes and the ways between them.
#[derive(Debug, Clone, Default)]
pub struct LaneGraph {
    /// By id less one; a removed lane leaves its place empty.
    lanes: Vec<Option<Lane>>,
    cells: HashMap<(i32, i32), Vec<LaneId>>,
    /// Raised whenever a lane or a way between lanes comes or goes.
    version: u32,
    /// The greatest speed of any lane there has been, which no route can beat.
    top_speed: f32,
}

impl LaneGraph {
    pub fn lane(&self, id: LaneId) -> Option<&Lane> {
        self.lanes.get((id as usize).checked_sub(1)?)?.as_ref()
    }

    fn lane_mut(&mut self, id: LaneId) -> Option<&mut Lane> {
        self.lanes.get_mut((id as usize).checked_sub(1)?)?.as_mut()
    }

    /// Every lane, in the order they were added.
    pub fn lanes(&self) -> impl Iterator<Item = (LaneId, &Lane)> {
        (self.lanes.iter().enumerate())
            .filter_map(|(i, lane)| Some((i as LaneId + 1, lane.as_ref()?)))
    }

    pub fn len(&self) -> usize {
        self.lanes.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.lanes.iter().all(Option::is_none)
    }

    /// One more than the greatest id there has been.
    pub(crate) fn slots(&self) -> usize {
        self.lanes.len() + 1
    }

    pub(crate) fn version(&self) -> u32 {
        self.version
    }

    pub(crate) fn top_speed(&self) -> f32 {
        self.top_speed
    }

    /// Adds a lane. `None` for fewer than two points that differ, and for numbers that are not
    /// sound.
    pub fn add(&mut self, desc: LaneDesc) -> Option<LaneId> {
        self.put(desc, false)
    }

    /// Adds a lane under an id it had before, as a save does. `None` where that is taken.
    pub fn add_as(&mut self, id: LaneId, desc: LaneDesc) -> Option<LaneId> {
        self.put_as(id, desc, false)
    }

    /// Keeps every id up to `last` from being given to a new lane.
    pub fn reserve(&mut self, last: LaneId) {
        let last = (last as usize).min(MAX_LANES);
        if last > self.lanes.len() {
            self.lanes.resize(last, None);
        }
    }

    /// The greatest id there has been.
    pub fn last_id(&self) -> LaneId {
        self.lanes.len() as LaneId
    }

    fn put(&mut self, desc: LaneDesc, connector: bool) -> Option<LaneId> {
        self.put_as(self.last_id() + 1, desc, connector)
    }

    fn put_as(&mut self, id: LaneId, mut desc: LaneDesc, connector: bool) -> Option<LaneId> {
        if id == NO_LANE || id as usize > MAX_LANES || self.lane(id).is_some() {
            return None;
        }
        let sound = desc.points.iter().all(|p| p.is_finite())
            && desc.points.len() <= MAX_POINTS
            && desc.width.is_finite()
            && desc.width > 0.0
            && desc.speed.is_finite()
            && desc.speed > 0.0
            && desc.kinds != 0;
        if !sound {
            return None;
        }
        desc.points.dedup_by(|b, a| a.distance(*b) < 1e-3);
        let mut along = vec![0.0];
        for pair in desc.points.windows(2) {
            along.push(along[along.len() - 1] + pair[0].distance(pair[1]));
        }
        if desc.points.len() < 2 || along[along.len() - 1] < SHORTEST {
            return None;
        }
        self.top_speed = self.top_speed.max(desc.speed);
        self.reserve(id);
        self.lanes[id as usize - 1] = Some(Lane {
            desc,
            along,
            next: Vec::new(),
            before: Vec::new(),
            beside: [NO_LANE; 2],
            connector,
            open: true,
            crossing: Vec::new(),
            clear_of: Vec::new(),
        });
        for cell in self.cells_of(id) {
            self.cells.entry(cell).or_default().push(id);
        }
        self.version += 1;
        Some(id)
    }

    /// The cells a lane passes through, each once.
    fn cells_of(&self, id: LaneId) -> Vec<(i32, i32)> {
        let Some(lane) = self.lane(id) else {
            return Vec::new();
        };
        let mut cells = Vec::new();
        for pair in lane.desc.points.windows(2) {
            let (lo, hi) = (pair[0].min(pair[1]), pair[0].max(pair[1]));
            let reach = lane.desc.width * 0.5;
            let (a, b) = (
                cell(lo.x - reach, lo.z - reach),
                cell(hi.x + reach, hi.z + reach),
            );
            // A long slanting stretch is walked in steps, not by the box round it.
            if (b.0 - a.0) * (b.1 - a.1) > 16 {
                let steps = (pair[0].distance(pair[1]) / (CELL * 0.5)).ceil();
                for i in 0..=steps as u32 {
                    let p = pair[0].lerp(pair[1], i as f32 / steps);
                    let (x, z) = cell(p.x, p.z);
                    cells.extend((-1..=1).flat_map(|i| (-1..=1).map(move |j| (x + i, z + j))));
                }
            } else {
                cells.extend((a.0..=b.0).flat_map(|x| (a.1..=b.1).map(move |z| (x, z))));
            }
        }
        cells.sort_unstable();
        cells.dedup();
        cells
    }

    /// Takes a lane away, with the connectors that led into it or out of it.
    pub fn remove(&mut self, id: LaneId) -> bool {
        let Some(lane) = self.lane(id) else {
            return false;
        };
        let (next, before) = (lane.next.clone(), lane.before.clone());
        let (beside, crossing) = (lane.beside, lane.crossing.clone());
        let connector = lane.connector;
        for cell in self.cells_of(id) {
            if let Some(there) = self.cells.get_mut(&cell) {
                there.retain(|&l| l != id);
                if there.is_empty() {
                    self.cells.remove(&cell);
                }
            }
        }
        self.lanes[id as usize - 1] = None;
        self.version += 1;
        for other in next.iter().chain(&before).chain(&beside).chain(&crossing) {
            if let Some(lane) = self.lane_mut(*other) {
                lane.next.retain(|&l| l != id);
                lane.before.retain(|&l| l != id);
                if let Some(i) = lane.crossing.iter().position(|&l| l == id) {
                    lane.crossing.remove(i);
                    lane.clear_of.remove(i);
                }
                lane.beside = lane.beside.map(|l| if l == id { NO_LANE } else { l });
            }
        }
        if !connector {
            for other in next.into_iter().chain(before) {
                if self.lane(other).is_some_and(|l| l.connector) {
                    self.remove(other);
                }
            }
        }
        true
    }

    /// Lets drivers go from the end of one lane into another. Where the ends touch, that is all;
    /// where they are apart a curved connector of `speed` and `priority` is laid between them.
    /// Answers the lane driven after `from`.
    pub fn connect(
        &mut self,
        from: LaneId,
        to: LaneId,
        speed: f32,
        priority: i32,
    ) -> Option<LaneId> {
        self.connect_as(self.last_id() + 1, from, to, speed, priority)
    }

    /// [`LaneGraph::connect`], the connector under an id it had before.
    pub fn connect_as(
        &mut self,
        id: LaneId,
        from: LaneId,
        to: LaneId,
        speed: f32,
        priority: i32,
    ) -> Option<LaneId> {
        let (a, b) = (self.lane(from)?, self.lane(to)?);
        let kinds = a.desc.kinds & b.desc.kinds;
        if kinds == 0 {
            return None;
        }
        let already = a.next.iter().copied().find(|&n| {
            n == to
                || self
                    .lane(n)
                    .is_some_and(|l| l.connector && l.next.contains(&to))
        });
        if already.is_some() {
            return already;
        }
        let (start, end) = (a.end(), b.start());
        let apart = start.distance(end);
        if apart <= TOUCHING {
            self.link(from, to);
            self.version += 1;
            return Some(to);
        }
        // A cubic whose handles are a third of the way for a straight crossing and give a
        // near-circle for a right angle.
        let (out, into) = (a.at(a.length()).1, b.at(0.0).1);
        let handle = apart * (0.39 - 0.055 * out.dot(into));
        let (p1, p2) = (start + out * handle, end - into * handle);
        let steps = ((apart / 1.5).ceil() as usize).clamp(4, 24);
        let points = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let u = 1.0 - t;
                start * (u * u * u)
                    + p1 * (3.0 * u * u * t)
                    + p2 * (3.0 * u * t * t)
                    + end * (t * t * t)
            })
            .collect();
        let width = a.desc.width.min(b.desc.width);
        let id = self.put_as(
            id,
            LaneDesc {
                points,
                width,
                speed,
                kinds,
                priority,
            },
            true,
        )?;
        self.link(from, id);
        self.link(id, to);
        self.find_crossings(id, from);
        Some(id)
    }

    fn link(&mut self, from: LaneId, to: LaneId) {
        if let Some(lane) = self.lane_mut(from) {
            lane.next.push(to);
        }
        if let Some(lane) = self.lane_mut(to) {
            lane.before.push(from);
        }
    }

    /// Notes which connectors cross `id`. Those from the same lane are not among them: who is in
    /// front there is settled already.
    fn find_crossings(&mut self, id: LaneId, from: LaneId) {
        let mut near: Vec<LaneId> = (self.cells_of(id).iter())
            .filter_map(|cell| self.cells.get(cell))
            .flatten()
            .copied()
            .filter(|&other| other != id)
            .collect();
        near.sort_unstable();
        near.dedup();
        let Some(mine) = self.lane(id) else { return };
        let crossing: Vec<(LaneId, f32, f32)> = (near.into_iter())
            .filter_map(|other| {
                let lane = self.lane(other)?;
                let crosses = lane.connector && !lane.before.contains(&from);
                let clear = crosses.then(|| cross(mine, lane))??;
                Some((other, clear, cross(lane, mine)?))
            })
            .collect();
        for &(other, _, clear) in &crossing {
            if let Some(lane) = self.lane_mut(other) {
                lane.crossing.push(id);
                lane.clear_of.push(clear);
            }
        }
        if let Some(lane) = self.lane_mut(id) {
            (lane.crossing, lane.clear_of) =
                (crossing.iter().map(|&(other, clear, _)| (other, clear))).unzip();
        }
    }

    /// Lets drivers change between two lanes that go the same way side by side.
    pub fn set_beside(&mut self, a: LaneId, b: LaneId) -> bool {
        if a == b || self.lane(a).is_none() || self.lane(b).is_none() {
            return false;
        }
        for (one, other) in [(a, b), (b, a)] {
            let lane = self.lane(one).expect("looked up above");
            if !lane.beside.contains(&other) && !lane.beside.contains(&NO_LANE) {
                return false;
            }
        }
        for (one, other) in [(a, b), (b, a)] {
            let lane = self.lane_mut(one).expect("looked up above");
            if !lane.beside.contains(&other)
                && let Some(free) = lane.beside.iter_mut().find(|l| **l == NO_LANE)
            {
                *free = other;
            }
        }
        self.version += 1;
        true
    }

    /// Opens a lane or closes it to drivers not yet on it. Routes still lead through it.
    pub fn set_open(&mut self, id: LaneId, open: bool) -> bool {
        self.lane_mut(id).map(|lane| lane.open = open).is_some()
    }

    pub fn set_speed(&mut self, id: LaneId, speed: f32) -> bool {
        if !speed.is_finite() || speed <= 0.0 {
            return false;
        }
        self.top_speed = self.top_speed.max(speed);
        (self.lane_mut(id))
            .map(|lane| lane.desc.speed = speed)
            .is_some()
    }

    /// The place on a lane nearest `point`, within `reach` metres, of lanes some of `kinds` may
    /// use. With a `heading` only lanes that go roughly that way count.
    pub fn nearest(
        &self,
        point: Vec3,
        heading: Option<Vec3>,
        reach: f32,
        kinds: u32,
    ) -> Option<Place> {
        if !point.is_finite() || !reach.is_finite() || reach < 0.0 {
            return None;
        }
        let (lo, hi) = (
            cell(point.x - reach, point.z - reach),
            cell(point.x + reach, point.z + reach),
        );
        let side = |a: i32, b: i32| i64::from(b) - i64::from(a) + 1;
        let mut near: Vec<LaneId> = if side(lo.0, hi.0) * side(lo.1, hi.1) > self.cells.len() as i64
        {
            self.lanes().map(|(id, _)| id).collect()
        } else {
            (lo.0..=hi.0)
                .flat_map(|x| (lo.1..=hi.1).map(move |z| (x, z)))
                .filter_map(|cell| self.cells.get(&cell))
                .flatten()
                .copied()
                .collect()
        };
        near.sort_unstable();
        near.dedup();
        let mut best: Option<(f32, Place)> = None;
        for id in near {
            let Some(lane) = self.lane(id) else { continue };
            if lane.desc.kinds & kinds == 0 {
                continue;
            }
            let (distance, away) = lane.nearest(point);
            let faces = heading.is_none_or(|way| lane.at(distance).1.dot(way) > 0.5);
            if faces && away <= reach && best.is_none_or(|(least, _)| away < least) {
                best = Some((away, Place { lane: id, distance }));
            }
        }
        best.map(|(_, place)| place)
    }

    /// Where `point` is along `lane`, and how far off it.
    pub fn along(&self, lane: LaneId, point: Vec3) -> Option<(f32, f32)> {
        self.lane(lane).map(|lane| lane.nearest(point))
    }

    /// Moves every lane by `-delta`, as a floating origin does the rest of the world.
    pub fn shift_origin(&mut self, delta: Vec3) {
        for lane in self.lanes.iter_mut().flatten() {
            for p in &mut lane.desc.points {
                *p -= delta;
            }
        }
        self.cells.clear();
        for id in 1..self.slots() as LaneId {
            for cell in self.cells_of(id) {
                self.cells.entry(cell).or_default().push(id);
            }
        }
    }
}

fn cell(x: f32, z: f32) -> (i32, i32) {
    ((x / CELL).floor() as i32, (z / CELL).floor() as i32)
}

/// The metres along `a` past which it is clear of `b`; `None` where they do not come so near that
/// cars on both would touch.
fn cross(a: &Lane, b: &Lane) -> Option<f32> {
    let clear = (a.desc.width + b.desc.width) * 0.4;
    let last = a.desc.points.windows(2).rposition(|p| {
        b.desc.points.windows(2).any(|q| {
            let level = (p[0].y - q[0].y).abs() < HEADROOM;
            level && segments_apart(p, q) < clear
        })
    })?;
    Some(a.along[last + 1])
}

/// How far apart two stretches are on the ground.
fn segments_apart(p: &[Vec3], q: &[Vec3]) -> f32 {
    let flat = |v: Vec3| (v.x, v.z);
    let ((ax, az), (bx, bz)) = (flat(p[0]), flat(p[1]));
    let ((cx, cz), (dx, dz)) = (flat(q[0]), flat(q[1]));
    let side = |ox: f32, oz: f32, px: f32, pz: f32, x: f32, z: f32| {
        (px - ox) * (z - oz) - (pz - oz) * (x - ox)
    };
    let apart = |s: f32, t: f32| (s > 0.0) != (t > 0.0);
    if apart(side(ax, az, bx, bz, cx, cz), side(ax, az, bx, bz, dx, dz))
        && apart(side(cx, cz, dx, dz, ax, az), side(cx, cz, dx, dz, bx, bz))
    {
        return 0.0;
    }
    let to = |x: f32, z: f32, ox: f32, oz: f32, px: f32, pz: f32| {
        let (wx, wz) = (px - ox, pz - oz);
        let long = (wx * wx + wz * wz).max(1e-12);
        let t = (((x - ox) * wx + (z - oz) * wz) / long).clamp(0.0, 1.0);
        let (ex, ez) = (x - ox - wx * t, z - oz - wz * t);
        (ex * ex + ez * ez).sqrt()
    };
    to(ax, az, cx, cz, dx, dz)
        .min(to(bx, bz, cx, cz, dx, dz))
        .min(to(cx, cz, ax, az, bx, bz))
        .min(to(dx, dz, ax, az, bx, bz))
}
