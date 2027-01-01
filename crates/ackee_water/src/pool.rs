//! Water filling ground (ABI 1.61): which ground a level reaches from a point, how it gets
//! there, and what a change to the ground does to it. No fluid is simulated. A level rises, and
//! three things make it look like water:
//!
//! - It only stands where it could have run to. Every corner of the ground knows its *spill
//!   height*, the lowest level at which water from the source comes to it, over the lowest of
//!   the ridges between.
//! - A hollow past a ridge fills from its own floor when the water tops the ridge, and the
//!   water behind waits until it has: it is a [`Sheet`] of its own until the two meet.
//! - Dug ground is such a hollow too, and a dam across the water leaves two bodies.
//!
//! All of it is on the ground's corners, in whole numbers from the terrain's own corner, and
//! comes out the same on every machine.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::basin::{BedGrid, Shared};

/// Corners are looked up by the million, and nobody picks them to collide.
#[derive(Debug, Clone, Copy, Default)]
struct CornerHasher(u64);

impl Hasher for CornerHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_i32(i32::from(*b)));
    }
    fn write_i32(&mut self, v: i32) {
        self.0 = (self.0.rotate_left(26) ^ u64::from(v as u32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<CornerHasher>>;

/// A corner of the ground.
pub type Corner = (i32, i32);

/// What is at a corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ground {
    /// Ground at a height.
    At(f32),
    /// Nothing water passes: a hole, or the end of the map.
    Wall,
    /// Water that is always there, at its level: an ocean.
    Sea(f32),
}

/// The ground a pool lies on.
pub trait Land {
    fn ground(&mut self, at: Corner) -> Ground;
    /// Metres between corners.
    fn cell(&self) -> f32;
}

/// The most corners one body covers; the ground past them is a wall.
pub const MAX_CORNERS: usize = 1 << 20;
/// A hollow shallower or smaller than this fills with what is around it.
const HOLLOW_DEPTH: f32 = 0.5;
const HOLLOW_AREA: f32 = 30.0;
/// Two levels this near are one.
const SAME: f32 = 0.01;
/// Triangle edges from a corner: the terrain's cells are split from +X to +Z.
const AROUND: [Corner; 6] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, -1), (-1, 1)];

fn step(a: Corner, d: Corner) -> Corner {
    (a.0 + d.0, a.1 + d.1)
}

/// Corners to a side of a page.
const PAGE: i32 = 64;
const NONE: u32 = u32::MAX;

/// A number by corner, in pages: water lies together, and is walked to the next corner.
#[derive(Debug, Clone, Default)]
struct ByCorner {
    pages: HashMap<Corner, u32>,
    numbers: Vec<[u32; (PAGE * PAGE) as usize]>,
}

impl ByCorner {
    fn slot((x, z): Corner) -> (Corner, usize) {
        let page = (x.div_euclid(PAGE), z.div_euclid(PAGE));
        let within = z.rem_euclid(PAGE) * PAGE + x.rem_euclid(PAGE);
        (page, within as usize)
    }

    fn get(&self, at: Corner) -> Option<u32> {
        let (page, within) = Self::slot(at);
        let number = self.numbers[*self.pages.get(&page)? as usize][within];
        (number != NONE).then_some(number)
    }

    fn set(&mut self, at: Corner, number: u32) {
        let (page, within) = Self::slot(at);
        let numbers = &mut self.numbers;
        let page = *self.pages.entry(page).or_insert_with(|| {
            numbers.push([NONE; (PAGE * PAGE) as usize]);
            numbers.len() as u32 - 1
        });
        numbers[page as usize][within] = number;
    }
}

/// A height as a key that sorts as it does.
fn key(height: f32) -> i64 {
    // To a tenth of a millimetre.
    (f64::from(height) * 10_000.0) as i64
}

#[derive(Debug, Clone, Copy)]
struct Reached {
    at: Corner,
    ground: f32,
    spill: f32,
    /// The hollow it is in, by index.
    hollow: Option<u32>,
}

/// A hollow past a ridge.
#[derive(Debug, Clone, Copy)]
struct Hollow {
    /// The level at which water comes over its lowest ridge.
    ridge: f32,
    floor: f32,
    corners: u32,
}

/// Where water from some corners comes to, under a level.
#[derive(Debug, Clone, Default)]
struct Flood {
    reached: Vec<Reached>,
    index: ByCorner,
    hollows: Vec<Hollow>,
    /// Ground too high to be reached, beside what is.
    rim: Vec<(Corner, f32)>,
    /// The level it runs off into the sea at.
    outlet: f32,
}

fn find(parents: &mut [u32], mut h: u32) -> u32 {
    while parents[h as usize] != h {
        parents[h as usize] = parents[parents[h as usize] as usize];
        h = parents[h as usize];
    }
    h
}

/// Floods from `sources`, each with the level it stands at already, up to `top`.
fn flood(land: &mut impl Land, sources: &[(Corner, f32)], top: f32) -> Flood {
    let mut out = Flood {
        outlet: f32::INFINITY,
        ..Default::default()
    };
    let mut rim = ByCorner::default();
    let mut heap = BinaryHeap::new();
    let mut parents: Vec<u32> = Vec::new();
    for &(at, stands) in sources {
        let Ground::At(ground) = land.ground(at) else {
            continue;
        };
        if ground.max(stands) >= top.max(stands + SAME) || out.index.get(at).is_some() {
            continue;
        }
        out.index.set(at, out.reached.len() as u32);
        out.reached.push(Reached {
            at,
            ground,
            spill: ground.max(stands),
            hollow: None,
        });
    }
    let sources = out.reached.len();
    // From the middle of water there is no way but into the same water.
    for (i, corner) in out.reached.iter().enumerate() {
        let inside = AROUND
            .iter()
            .all(|d| out.index.get(step(corner.at, *d)).is_some());
        if !inside {
            heap.push(Reverse((key(corner.spill), i as u32)));
        }
    }
    while let Some(Reverse((_, index))) = heap.pop() {
        let from = out.reached[index as usize];
        for d in AROUND {
            let at = step(from.at, d);
            if let Some(other) = out.index.get(at) {
                // Two parts of one hollow, entered over ridges of the same height.
                let other = out.reached[other as usize];
                if let (Some(a), Some(b)) = (from.hollow, other.hollow)
                    && from.spill == other.spill
                {
                    let (a, b) = (find(&mut parents, a), find(&mut parents, b));
                    parents[a.max(b) as usize] = a.min(b);
                }
                continue;
            }
            let ground = match land.ground(at) {
                Ground::At(ground) => ground,
                Ground::Wall => continue,
                Ground::Sea(level) => {
                    out.outlet = out.outlet.min(from.spill.max(level));
                    continue;
                }
            };
            let spill = ground.max(from.spill);
            if ground >= top || out.reached.len() >= MAX_CORNERS {
                if rim.get(at).is_none() {
                    rim.set(at, 0);
                    out.rim.push((at, ground));
                }
                continue;
            }
            let hollow = (ground < spill).then(|| match out.reached[index as usize].hollow {
                Some(same) if from.spill == spill => same,
                _ => {
                    let new = parents.len() as u32;
                    parents.push(new);
                    out.hollows.push(Hollow {
                        ridge: spill,
                        floor: ground,
                        corners: 0,
                    });
                    // Every way down from this ridge is into the same hollow.
                    out.reached[index as usize].hollow = Some(new);
                    new
                }
            });
            let next = out.reached.len() as u32;
            out.index.set(at, next);
            heap.push(Reverse((key(spill), next)));
            out.reached.push(Reached {
                at,
                ground,
                spill,
                hollow,
            });
        }
    }
    // Ridges and the water already there were lent their hollow's number, to send all that is
    // below them into one: they are not in it.
    for (i, corner) in out.reached.iter_mut().enumerate() {
        corner.hollow = match corner.hollow {
            Some(h) if corner.ground < corner.spill && i >= sources => Some(find(&mut parents, h)),
            _ => None,
        };
        if let Some(h) = corner.hollow {
            let hollow = &mut out.hollows[h as usize];
            hollow.corners += 1;
            hollow.floor = hollow.floor.min(corner.ground);
        }
    }
    out
}

/// A level surface of a pool: the pool itself, or a hollow filling past a ridge.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// Tells it from the pool's others; the pool itself is 0.
    pub id: u32,
    pub level: f32,
    /// The ground under it, in the terrain's corners' space (metres from corner 0, 0).
    pub bed: Shared<BedGrid>,
}

#[derive(Debug, Clone)]
struct Filling {
    id: u32,
    hollow: u32,
    level: f32,
    bed: Shared<BedGrid>,
}

/// A body of water filling ground.
#[derive(Debug, Clone)]
pub struct Pool {
    /// Where it was poured in.
    source: Corner,
    level: f32,
    /// The level asked for, and the one it can reach: water runs off into the sea past that.
    wanted: f32,
    goal: f32,
    /// Metres a second it rises and falls by; at once when zero.
    rate: f32,
    flood: Flood,
    /// By hollow: whether the pool's own surface is in it.
    joined: Vec<bool>,
    filling: Vec<Filling>,
    bed: Shared<BedGrid>,
    next_id: u32,
}

/// What a change of the ground did besides changing the pool.
#[derive(Debug, Default)]
pub struct Regrounded {
    /// Water a dam cut off, now bodies of their own.
    pub parted: Vec<Pool>,
}

impl Pool {
    /// Water from `source` toward `level`. `None` where there is no ground or it is at or above
    /// the level.
    pub fn new(land: &mut impl Land, source: Corner, level: f32, rate: f32) -> Option<Self> {
        let Ground::At(ground) = land.ground(source) else {
            return None;
        };
        if !(level.is_finite() && rate.is_finite()) || ground >= level {
            return None;
        }
        let mut pool = Self {
            source,
            level: ground,
            wanted: level,
            goal: level,
            rate: rate.max(0.0),
            flood: Flood::default(),
            joined: Vec::new(),
            filling: Vec::new(),
            bed: BedGrid::default().into(),
            next_id: 1,
        };
        pool.survey(land);
        pool.start();
        Some(pool)
    }

    /// The level it stands at: of the pool, not of a hollow still filling.
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Where it was poured in.
    pub fn source(&self) -> Corner {
        self.source
    }

    /// The lowest ground it takes in.
    pub fn floor(&self) -> f32 {
        let all = self.flood.reached.iter().map(|c| c.ground);
        all.fold(self.level, f32::min)
    }

    /// The level it is on its way to.
    pub fn goal(&self) -> f32 {
        self.goal
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// Whether anything of it is still to move.
    pub fn moving(&self) -> bool {
        self.level != self.goal || !self.filling.is_empty()
    }

    /// Whether no ground is under its surface.
    pub fn is_dry(&self) -> bool {
        self.filling.is_empty() && !self.wet().any(|_| true)
    }

    /// The pool's surface, and the hollows filling.
    pub fn sheets(&self) -> Vec<Sheet> {
        std::iter::once(Sheet {
            id: 0,
            level: self.level,
            bed: self.bed.clone(),
        })
        .chain(self.filling.iter().map(|f| Sheet {
            id: f.id,
            level: f.level,
            bed: f.bed.clone(),
        }))
        .collect()
    }

    fn is_joined(&self, corner: &Reached) -> bool {
        corner.hollow.is_none_or(|h| self.joined[h as usize])
    }

    /// The corners under the pool's own surface, with their ground.
    pub fn wet(&self) -> impl Iterator<Item = (Corner, f32)> + '_ {
        self.flood
            .reached
            .iter()
            .filter(|c| c.ground < self.level && self.is_joined(c))
            .map(|c| (c.at, c.ground))
    }

    /// Square metres under its surfaces.
    pub fn area(&self, cell: f32) -> f32 {
        let filling = |c: &&Reached| {
            self.filling
                .iter()
                .any(|f| Some(f.hollow) == c.hollow && c.ground < f.level)
        };
        let more = match self.filling.is_empty() {
            true => 0,
            false => self.flood.reached.iter().filter(filling).count(),
        };
        (self.wet().count() + more) as f32 * cell * cell
    }

    /// The corners it takes in, whatever its level: `[x0, z0, x1, z1]`.
    pub fn bounds(&self) -> [i32; 4] {
        let all = self.flood.reached.iter().map(|c| c.at);
        all.chain(self.flood.rim.iter().map(|(at, _)| *at)).fold(
            [self.source.0, self.source.1, self.source.0, self.source.1],
            |b, at| {
                [
                    b[0].min(at.0),
                    b[1].min(at.1),
                    b[2].max(at.0),
                    b[3].max(at.1),
                ]
            },
        )
    }

    /// How much work surveying the ground is.
    pub fn corners(&self) -> usize {
        self.flood.reached.len()
    }

    /// Sends the water to another level, at `rate` from now on. Answers whether it is a level.
    pub fn set_level(&mut self, land: &mut impl Land, level: f32, rate: f32) -> bool {
        if !(level.is_finite() && rate.is_finite()) {
            return false;
        }
        self.rate = rate.max(0.0);
        if level > self.wanted.max(self.level) || self.goal < self.wanted {
            self.wanted = level;
            self.resurvey(land);
        } else {
            self.wanted = level;
            self.goal = level;
        }
        true
    }

    /// Where the flood starts from now: every corner under water, at its level; or the source,
    /// when it is dry.
    fn survey(&mut self, land: &mut impl Land) {
        let level = self.level;
        let mut sources: Vec<(Corner, f32)> = self
            .wet()
            .filter_map(|(at, _)| match land.ground(at) {
                Ground::At(now) if now < level => Some((at, level)),
                _ => None,
            })
            .collect();
        let dry = sources.is_empty();
        if dry {
            sources.push((self.source, f32::NEG_INFINITY));
        }
        let top = self.wanted.max(self.level);
        self.flood = flood(land, &sources, top);
        // Water cannot stand higher than where it runs off into the sea.
        self.goal = self.wanted.min(self.flood.outlet);
        let significant = |h: &Hollow| {
            h.ridge - h.floor > HOLLOW_DEPTH
                && h.corners as f32 * land.cell() * land.cell() > HOLLOW_AREA
        };
        self.joined = self.flood.hollows.iter().map(|h| !significant(h)).collect();
    }

    /// A pool just poured: its first hollow, below the source, is the pool itself, from its
    /// floor up.
    fn start(&mut self) {
        let level = self.level;
        for (hollow, joined) in self.flood.hollows.iter().zip(&mut self.joined) {
            if hollow.ridge <= level + SAME && hollow.corners > 0 {
                *joined = true;
                self.level = self.level.min(hollow.floor);
            }
        }
        if self.rate == 0.0 {
            self.advance(0.0);
        }
        self.rebed();
    }

    /// Surveys the ground again, keeping the water that stands and the hollows half full.
    fn resurvey(&mut self, land: &mut impl Land) {
        let before: HashMap<Corner, f32> = self
            .filling
            .iter()
            .flat_map(|f| {
                self.flood
                    .reached
                    .iter()
                    .filter(|c| c.hollow == Some(f.hollow) && c.ground < f.level)
                    .map(|c| (c.at, f.level))
            })
            .collect();
        let was_dry = !self.wet().any(|_| true);
        self.survey(land);
        self.filling.clear();
        if was_dry {
            if let Ground::At(ground) = land.ground(self.source) {
                self.level = ground;
            }
            self.start();
            return;
        }
        self.open(|at| before.get(&at).copied());
        self.rebed();
    }

    /// The ground changed: finds the water's new shore, sends it into what was dug and parts
    /// what a dam cut off. `standing` is the level of other water at a corner, which a hollow
    /// starts from.
    pub fn reground(
        &mut self,
        land: &mut impl Land,
        standing: impl Fn(Corner) -> Option<f32>,
    ) -> Regrounded {
        let mut out = Regrounded::default();
        if self.level <= self.goal {
            out.parted = self.part(land);
        }
        self.resurvey(land);
        for filling in &mut self.filling {
            let there = self
                .flood
                .reached
                .iter()
                .filter(|c| c.hollow == Some(filling.hollow) && c.ground < filling.level + SAME)
                .find_map(|c| standing(c.at));
            filling.level = filling.level.max(there.unwrap_or(f32::NEG_INFINITY));
        }
        out
    }

    /// Takes away all but one of the separate stretches the water is now in, as pools.
    fn part(&mut self, land: &mut impl Land) -> Vec<Pool> {
        let (level, cell) = (self.level, land.cell());
        let wet: Vec<(Corner, f32)> = self
            .wet()
            .filter_map(|(at, _)| match land.ground(at) {
                Ground::At(now) if now < level => Some((at, now)),
                _ => None,
            })
            .collect();
        let mut index = ByCorner::default();
        for (i, (at, _)) in wet.iter().enumerate() {
            index.set(*at, i as u32);
        }
        // Stretch by stretch: its corners and its lowest.
        let mut stretch_of = vec![NONE; wet.len()];
        let mut stretches: Vec<(u32, Corner, f32)> = Vec::new();
        for first in 0..wet.len() {
            if stretch_of[first] != NONE {
                continue;
            }
            let id = stretches.len() as u32;
            let (mut count, mut lowest) = (0, wet[first]);
            let mut stack = vec![first as u32];
            stretch_of[first] = id;
            while let Some(i) = stack.pop() {
                count += 1;
                let (at, ground) = wet[i as usize];
                if ground < lowest.1 || (ground == lowest.1 && at < lowest.0) {
                    lowest = (at, ground);
                }
                for d in AROUND {
                    if let Some(next) = index.get(step(at, d))
                        && stretch_of[next as usize] == NONE
                    {
                        stretch_of[next as usize] = id;
                        stack.push(next);
                    }
                }
            }
            stretches.push((count, lowest.0, lowest.1));
        }
        let open = |at: Corner| index.get(at).map(|i| stretch_of[i as usize]);
        if stretches.len() < 2 && open(self.source).is_some() {
            return Vec::new();
        }
        // The one with the source in it stays, or the largest.
        let keeps = match open(self.source) {
            Some(id) => id,
            None => {
                let largest = stretches
                    .iter()
                    .enumerate()
                    .max_by_key(|(i, s)| (s.0, Reverse(*i)));
                let Some((id, stretch)) = largest else {
                    return Vec::new();
                };
                self.source = stretch.1;
                id as u32
            }
        };
        let mut parted = Vec::new();
        for (id, &(count, lowest, floor)) in stretches.iter().enumerate() {
            let small = level - floor <= HOLLOW_DEPTH || count as f32 * cell * cell <= HOLLOW_AREA;
            if id as u32 == keeps || small {
                continue;
            }
            if let Some(mut pool) = Pool::new(land, lowest, level, 0.0) {
                pool.rate = self.rate;
                parted.push(pool);
            }
            // No longer this pool's: the corners are no source of its next flood.
            self.flood.reached.retain(|c| open(c.at) != Some(id as u32));
        }
        parted
    }

    /// Opens the hollows the level has topped the ridges of: to join where there is no rate,
    /// else to fill from the floor, or from `from` where it says.
    fn open(&mut self, from: impl Fn(Corner) -> Option<f32>) {
        for h in 0..self.flood.hollows.len() {
            let hollow = self.flood.hollows[h];
            if self.joined[h]
                || hollow.corners == 0
                || hollow.ridge > self.level + SAME
                || self.filling.iter().any(|f| f.hollow == h as u32)
            {
                continue;
            }
            if self.rate == 0.0 {
                self.joined[h] = true;
                continue;
            }
            let inside = |c: &&Reached| c.hollow == Some(h as u32);
            let had = self
                .flood
                .reached
                .iter()
                .filter(inside)
                .find_map(|c| from(c.at));
            self.filling.push(Filling {
                id: self.next_id,
                hollow: h as u32,
                level: had.unwrap_or(hollow.floor).max(hollow.floor),
                bed: self.grid(|c| c.hollow == Some(h as u32)).into(),
            });
            self.next_id += 1;
        }
    }

    /// Moves the water on by `dt` seconds. Whether the ground its own surface covers changed.
    pub fn advance(&mut self, dt: f32) -> bool {
        let joined = self.joined.iter().filter(|j| **j).count();
        if self.rate == 0.0 {
            self.level = self.goal;
            self.filling.clear();
            self.open(|_| None);
        } else {
            let by = self.rate * dt;
            for filling in &mut self.filling {
                filling.level += by;
            }
            let (level, all) = (self.level, &mut self.joined);
            self.filling.retain(|f| {
                let full = f.level >= level - SAME;
                all[f.hollow as usize] |= full;
                !full
            });
            if self.level > self.goal {
                self.level = (self.level - by).max(self.goal);
            } else if self.filling.is_empty() && self.level < self.goal {
                // Up to the lowest ridge in the way, where the water waits.
                let ridge = self
                    .flood
                    .hollows
                    .iter()
                    .zip(&self.joined)
                    .filter(|(h, joined)| !**joined && h.corners > 0)
                    .map(|(h, _)| h.ridge)
                    .fold(f32::INFINITY, f32::min);
                self.level = (self.level + by).min(self.goal).min(ridge.max(self.level));
                self.open(|_| None);
            }
        }
        let changed = self.joined.iter().filter(|j| **j).count() != joined;
        if changed {
            self.rebed();
        }
        changed
    }

    fn rebed(&mut self) {
        self.bed = self.grid(|c| self.is_joined(c)).into();
    }

    /// The ground of the corners `take` says yes to, with the rim round them.
    fn grid(&self, take: impl Fn(&Reached) -> bool) -> BedGrid {
        let taken: Vec<(Corner, f32)> = self
            .flood
            .reached
            .iter()
            .filter(|c| take(c))
            .map(|c| (c.at, c.ground))
            .collect();
        let (mut lo, mut hi) = ([i32::MAX; 2], [i32::MIN; 2]);
        for ((x, z), _) in &taken {
            lo = [lo[0].min(*x), lo[1].min(*z)];
            hi = [hi[0].max(*x), hi[1].max(*z)];
        }
        if taken.is_empty() {
            return BedGrid {
                cell: 1.0,
                ..Default::default()
            };
        }
        let (lo, hi) = (lo.map(|c| c - 1), hi.map(|c| c + 1));
        let size = [0, 1].map(|a| (hi[a] - lo[a] + 1) as u32);
        let mut bed = vec![f32::INFINITY; (size[0] * size[1]) as usize];
        let slot = |(x, z): Corner| ((z - lo[1]) as u32 * size[0] + (x - lo[0]) as u32) as usize;
        let inside = |(x, z): Corner| (lo[0]..=hi[0]).contains(&x) && (lo[1]..=hi[1]).contains(&z);
        for &(at, ground) in &self.flood.rim {
            if inside(at) {
                bed[slot(at)] = ground;
            }
        }
        // A hollow's ridge is ground of the pool's, and its rim.
        for &(at, _) in &taken {
            for d in AROUND {
                let next = step(at, d);
                if let Some(i) = self.flood.index.get(next)
                    && let Some(corner) = self.flood.reached.get(i as usize)
                    && corner.at == next
                {
                    bed[slot(next)] = corner.ground;
                }
            }
        }
        for &(at, ground) in &taken {
            bed[slot(at)] = ground;
        }
        BedGrid {
            min: lo.map(|c| c as f32),
            cell: 1.0,
            size,
            bed,
        }
    }

    /// Whether `other` is wholly under this pool's surface: nothing of it shows.
    pub fn covers(&self, other: &Pool) -> bool {
        if other.level > self.level + SAME || !other.filling.is_empty() {
            return false;
        }
        let mut any = false;
        for (at, ground) in other.wet() {
            any = true;
            let here = self
                .flood
                .index
                .get(at)
                .and_then(|i| self.flood.reached.get(i as usize));
            if ground >= self.level || !here.is_some_and(|c| self.is_joined(c)) {
                return false;
            }
        }
        any
    }

    /// The level of its water over a corner.
    pub fn level_at(&self, at: Corner) -> Option<f32> {
        let corner = self.flood.reached.get(self.flood.index.get(at)? as usize)?;
        let level = match corner.hollow {
            Some(h) if !self.joined[h as usize] => {
                self.filling.iter().find(|f| f.hollow == h)?.level
            }
            _ => self.level,
        };
        (corner.ground < level).then_some(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ground drawn as text: a digit is its height, `#` a wall and `~` a sea at 4.
    struct Map(Vec<Vec<char>>);

    impl Map {
        fn new(rows: &[&str]) -> Self {
            Self(rows.iter().map(|r| r.chars().collect()).collect())
        }
        fn set(&mut self, columns: std::ops::Range<usize>, c: char) {
            for row in &mut self.0 {
                for column in columns.clone() {
                    if row[column] != '9' {
                        row[column] = c;
                    }
                }
            }
        }
    }

    impl Land for Map {
        fn ground(&mut self, (x, z): Corner) -> Ground {
            let row = usize::try_from(z).ok().and_then(|z| self.0.get(z));
            match row.and_then(|r| r.get(usize::try_from(x).ok()?)) {
                None | Some('#') => Ground::Wall,
                Some('~') => Ground::Sea(4.0),
                Some(c) => Ground::At(c.to_digit(10).unwrap() as f32),
            }
        }
        fn cell(&self) -> f32 {
            2.0
        }
    }

    /// Two valleys, floors at 1 and 0, with a ridge at 3 between them.
    fn valleys() -> Map {
        Map::new(&[
            "99999999999999999",
            "91111113000000009",
            "91111113000000009",
            "91111113000000009",
            "99999999999999999",
        ])
    }

    fn run(pool: &mut Pool, seconds: f32) {
        for _ in 0..(seconds * 60.0) as u32 {
            pool.advance(1.0 / 60.0);
        }
    }

    #[test]
    fn water_stays_behind_a_ridge_it_has_not_topped() {
        let mut pool = Pool::new(&mut valleys(), (2, 2), 2.5, 1.0).unwrap();
        assert_eq!(pool.level(), 1.0, "from the floor");
        run(&mut pool, 1.0);
        assert!((pool.level() - 2.0).abs() < 0.02, "{}", pool.level());
        run(&mut pool, 2.0);
        assert_eq!(pool.level(), 2.5);
        assert!(!pool.moving());
        assert!(pool.level_at((3, 2)).is_some() && pool.level_at((10, 2)).is_none());
        // And the next valley, lower though it is, is no part of the bed.
        assert_eq!(pool.sheets()[0].bed.height(10.0, 2.0), f32::INFINITY);
    }

    #[test]
    fn past_a_ridge_the_next_valley_fills_from_its_floor_while_the_first_waits() {
        let mut pool = Pool::new(&mut valleys(), (2, 2), 5.0, 1.0).unwrap();
        run(&mut pool, 3.0);
        assert!((pool.level() - 3.0).abs() < 0.02, "{}", pool.level());
        let second = pool.level_at((10, 2)).expect("running over");
        assert!((0.5..1.5).contains(&second), "{second}");
        assert_eq!(pool.sheets().len(), 2);
        run(&mut pool, 2.2);
        assert_eq!(pool.sheets().len(), 1, "one water now");
        assert!(pool.level() > 3.0);
        run(&mut pool, 3.0);
        assert_eq!(pool.level_at((10, 2)), Some(5.0));
        // At once, when there is no rate.
        let pool = Pool::new(&mut valleys(), (2, 2), 5.0, 0.0).unwrap();
        assert_eq!(pool.level_at((10, 2)), Some(5.0));
        assert!(!pool.moving());
    }

    #[test]
    fn draining_uncovers_the_ground_and_it_can_be_filled_again() {
        let mut land = valleys();
        let mut pool = Pool::new(&mut land, (2, 2), 2.5, 0.0).unwrap();
        assert!(pool.set_level(&mut land, 0.0, 1.0));
        run(&mut pool, 3.0);
        assert!(pool.is_dry() && !pool.moving());
        assert!(pool.set_level(&mut land, 2.0, 1.0));
        run(&mut pool, 3.0);
        assert_eq!(pool.level_at((2, 2)), Some(2.0));
        assert!(!pool.set_level(&mut land, f32::NAN, 1.0));
    }

    #[test]
    fn a_cut_through_the_ridge_lets_the_water_through_from_the_floor_up() {
        let mut land = valleys();
        let mut pool = Pool::new(&mut land, (2, 2), 2.5, 1.0).unwrap();
        run(&mut pool, 3.0);
        land.set(7..8, '1');
        let parted = pool.reground(&mut land, |_| None).parted;
        assert!(parted.is_empty());
        assert_eq!(pool.level_at((2, 2)), Some(2.5), "what stood, stands");
        let second = pool.level_at((10, 2));
        assert!(second.is_none_or(|l| l < 0.5), "{second:?}");
        run(&mut pool, 3.0);
        assert_eq!(pool.level_at((10, 2)), Some(2.5));
        // Other water already there is what it rises from.
        let mut pool = Pool::new(&mut valleys(), (2, 2), 2.5, 1.0).unwrap();
        run(&mut pool, 3.0);
        pool.reground(&mut land, |at| (at.0 > 7).then_some(2.0));
        assert_eq!(pool.level_at((10, 2)), Some(2.0));
    }

    #[test]
    fn a_dam_parts_the_water_and_each_side_moves_alone() {
        let mut land = valleys();
        let mut pool = Pool::new(&mut land, (2, 2), 5.0, 0.0).unwrap();
        land.set(7..8, '8');
        let mut parted = pool.reground(&mut land, |_| None).parted;
        assert_eq!(parted.len(), 1);
        let other = &mut parted[0];
        assert_eq!(pool.level_at((2, 2)), Some(5.0));
        assert_eq!(pool.level_at((10, 2)), None);
        assert_eq!(other.level_at((10, 2)), Some(5.0));
        assert_eq!(other.level_at((2, 2)), None);
        other.set_level(&mut land, 1.0, 0.0);
        other.advance(0.1);
        assert_eq!(other.level_at((10, 2)), Some(1.0));
        assert!(!pool.covers(other));
        // The dam gone, the higher water takes the lower in.
        land.set(7..8, '3');
        pool.reground(&mut land, |_| None);
        assert!(pool.covers(other));
    }

    #[test]
    fn water_rises_no_higher_than_where_it_meets_the_sea() {
        let rows = [
            "9999999999",
            "911111111~",
            "911111111~",
            "911111111~",
            "9999999999",
        ];
        let mut land = Map::new(&rows);
        let pool = Pool::new(&mut land, (2, 2), 8.0, 0.0).unwrap();
        assert_eq!(pool.level(), 4.0);
        // A wall is no outlet; raising the shore lifts the limit.
        land.set(8..9, '6');
        let pool = Pool::new(&mut land, (2, 2), 8.0, 0.0).unwrap();
        assert_eq!(pool.level(), 6.0);
        assert!(Pool::new(&mut land, (9, 2), 8.0, 0.0).is_none(), "the sea");
        assert!(Pool::new(&mut land, (8, 2), 5.0, 0.0).is_none(), "dry land");
    }

    #[test]
    fn water_follows_ground_raised_under_it_and_dug_beside_it() {
        let mut land = valleys();
        let mut pool = Pool::new(&mut land, (2, 2), 2.5, 0.0).unwrap();
        land.set(1..3, '4');
        pool.reground(&mut land, |_| None);
        assert_eq!(pool.level_at((2, 2)), None, "land now, source or not");
        assert_eq!(pool.level_at((4, 2)), Some(2.5));
        land.set(1..3, '0');
        pool.reground(&mut land, |_| None);
        pool.advance(0.1);
        assert_eq!(pool.level_at((2, 2)), Some(2.5));
    }
}
