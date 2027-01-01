//! The drivers, and the step that moves them.

use crate::graph::{Lane, LaneGraph, LaneId, NO_LANE, Place};

/// What a driver is doing ([`Driver::state`]).
pub mod state {
    /// It is where it was sent, and stands there.
    pub const ARRIVED: u32 = 1 << 0;
    /// It waits for its turn, a closed lane or room past a junction.
    pub const WAITING: u32 = 1 << 1;
    /// No way leads to where it was sent, or it is on no lane.
    pub const LOST: u32 = 1 << 2;
    /// The physics moves it.
    pub const PHYSICAL: u32 = 1 << 3;
    /// Once it has arrived it is out of others' way, as if parked.
    pub const PULLED_OVER: u32 = 1 << 4;
}

/// Cars a step finds routes for, so a city sent off at once does not stop a frame.
const ROUTES_A_STEP: usize = 48;
/// Steps between a car's looks at the lane beside it.
const CHANGE_EVERY: u64 = 8;
/// Seconds after a change before it looks for a quicker lane again.
const SETTLE: f32 = 8.0;
/// Metres left of a lane below which nobody changes it only to go faster.
const TOO_LATE: f32 = 80.0;
/// Seconds waited that count for one of priority.
const PATIENCE: f32 = 10.0;
/// A share of a lane's width a car moves sideways in a second.
const SIDEWAYS: f32 = 0.4;
/// How near its goal counts as there, in metres.
const THERE: f32 = 1.0;
/// Hardest braking of any car, in metres a second squared.
const PANIC: f32 = 9.0;

/// What a route leads to when the next step is to look for it again.
const UNKNOWN: LaneId = LaneId::MAX;

/// [`Car::measured`] of a car nothing but the traffic moves.
pub const NO_MEASURE: f32 = f32::NEG_INFINITY;

/// A driver: where it is, where it is going and how it drives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Driver {
    pub lane: LaneId,
    /// Metres from the lane's start to the car's middle.
    pub distance: f32,
    pub speed: f32,
    /// Metres to the right of the lane's middle, while it changes lanes.
    pub side: f32,
    /// Where it is going; with no lane it wanders, taking any way at each junction.
    pub goal_lane: LaneId,
    pub goal_distance: f32,
    /// Bits of [`state`].
    pub state: u32,
    /// Which lanes it may use.
    pub kinds: u32,
    pub length: f32,
    /// A share of each lane's speed it drives at.
    pub pace: f32,
    /// Metres a second squared it speeds up by and slows comfortably by.
    pub acceleration: f32,
    pub braking: f32,
    /// Seconds it keeps behind the car in front, and metres between them when they stand.
    pub headway: f32,
    pub gap: f32,
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            lane: NO_LANE,
            distance: 0.0,
            speed: 0.0,
            side: 0.0,
            goal_lane: NO_LANE,
            goal_distance: 0.0,
            state: 0,
            kinds: 1,
            length: 4.5,
            pace: 1.0,
            acceleration: 1.8,
            braking: 2.5,
            headway: 1.2,
            gap: 2.0,
        }
    }
}

/// A driver and what the traffic remembers of it between steps.
#[derive(Debug, Clone, PartialEq)]
pub struct Car {
    pub driver: Driver,
    /// The lanes it will drive, its own first.
    pub route: Vec<LaneId>,
    /// The goal the route leads to.
    routed: Place,
    /// The graph the route was found on.
    version: u32,
    /// The crossing it has the turn on, and the one it is leaving.
    turn: LaneId,
    leaving: LaneId,
    /// Seconds it has waited for a turn, since it changed lanes, and at a stop.
    waited: f32,
    settled: f32,
    stood: f32,
    /// What the ways it wanders are picked by.
    pub seed: u32,
    /// Something in the road that does not drive by the traffic, such as a player's car: it is
    /// kept clear of and not moved.
    pub obstacle: bool,
    /// Where the physics has it along its lane, which may be past the end, and its speed is in
    /// `driver`; [`NO_MEASURE`] for a car the traffic moves.
    pub measured: f32,
    /// The acceleration it wanted in the last step, for whatever drives it by the physics.
    pub wish: f32,
    /// The timetable it keeps, by its place in [`Traffic::schedules`], and the stop it is going
    /// to.
    pub schedule: Option<(usize, usize)>,
}

impl Car {
    pub fn new(driver: Driver, seed: u32) -> Self {
        Self {
            driver,
            route: Vec::new(),
            routed: Place {
                lane: UNKNOWN,
                distance: 0.0,
            },
            version: 0,
            turn: NO_LANE,
            leaving: NO_LANE,
            waited: 0.0,
            settled: 0.0,
            stood: 0.0,
            seed,
            obstacle: false,
            measured: NO_MEASURE,
            wish: 0.0,
            schedule: None,
        }
    }

    /// Whether others must keep clear of it.
    fn in_the_way(&self) -> bool {
        const PARKED: u32 = state::ARRIVED | state::PULLED_OVER;
        self.driver.lane != NO_LANE && self.driver.state & PARKED != PARKED
    }
}

/// A stop of a [`Schedule`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub place: Place,
    /// The least seconds it stands there.
    pub dwell: f32,
}

/// Stops called at one after another, round and round.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schedule {
    pub stops: Vec<Stop>,
    /// The least seconds between one car leaving a stop and the next.
    pub headway: f32,
    /// When a car last left each stop.
    left: Vec<f64>,
}

impl Car {
    /// Sends it along lanes it was not on before: put down somewhere else by the game.
    pub fn moved(&mut self) {
        self.route.clear();
        self.routed.lane = UNKNOWN;
        (self.turn, self.leaving) = (NO_LANE, NO_LANE);
    }
}

impl Schedule {
    pub fn new(stops: Vec<Stop>, headway: f32) -> Self {
        let left = vec![f64::NEG_INFINITY; stops.len()];
        Self {
            stops,
            headway,
            left,
        }
    }
}

/// A car in the order of its lane.
#[derive(Debug, Clone, Copy)]
struct Spot {
    lane: LaneId,
    distance: f32,
    car: u32,
}

/// Lanes and the clock drivers on them go by.
#[derive(Debug, Clone, Default)]
pub struct Traffic {
    pub graph: LaneGraph,
    pub schedules: Vec<Schedule>,
    /// Seconds stepped.
    pub time: f64,
    tick: u64,
    /// Which car routes are looked for from first.
    next_route: usize,
    spots: Vec<Spot>,
    /// Where each lane's cars begin in `spots`; one more than there are lanes.
    starts: Vec<u32>,
    /// How full each lane is, 0 to 1.
    busy: Vec<f32>,
    /// How many cars have the turn on each crossing.
    turns: Vec<u32>,
    /// How far along each crossing the back of the last of them is; before its start for one yet
    /// to come.
    passed: Vec<f32>,
}

/// What a car finds ahead.
struct Ahead {
    /// Metres from its front to what it must not pass, and how fast that goes.
    room: f32,
    speed: f32,
}

impl Traffic {
    pub fn new(graph: LaneGraph) -> Self {
        Self {
            graph,
            ..Self::default()
        }
    }

    /// How full each lane was in the last step, by lane, for [`LaneGraph::route`].
    pub fn busy(&self) -> &[f32] {
        &self.busy
    }

    /// Moves every car on by `dt` seconds.
    pub fn step(&mut self, cars: &mut [Car], dt: f32) {
        if dt.is_nan() || dt <= 0.0 {
            return;
        }
        self.time += f64::from(dt);
        self.tick += 1;
        self.keep_timetables(cars, dt);
        self.find_routes(cars);
        self.line_up(cars);
        self.give_turns(cars, dt);
        let wishes: Vec<f32> = (0..cars.len()).map(|i| self.wish(cars, i)).collect();
        for (car, wish) in cars.iter_mut().zip(wishes) {
            car.wish = wish;
            self.advance(car, wish, dt);
        }
        self.change_lanes(cars, dt);
    }

    /// Sends cars with a timetable on from the stops they have stood at long enough.
    fn keep_timetables(&mut self, cars: &mut [Car], dt: f32) {
        for car in cars {
            let Some((which, stop)) = car.schedule else {
                continue;
            };
            let Some(schedule) = self.schedules.get_mut(which) else {
                car.schedule = None;
                continue;
            };
            let Some(&now) = schedule.stops.get(stop) else {
                continue;
            };
            let d = &mut car.driver;
            (d.goal_lane, d.goal_distance) = (now.place.lane, now.place.distance);
            let there = d.state & state::ARRIVED != 0 && car.routed == now.place;
            if !there {
                car.stood = 0.0;
                continue;
            }
            car.stood += dt;
            let spaced = self.time - schedule.left[stop] >= f64::from(schedule.headway);
            if car.stood >= now.dwell && spaced {
                schedule.left[stop] = self.time;
                let next = (stop + 1) % schedule.stops.len();
                car.schedule = Some((which, next));
                car.stood = 0.0;
                let to = schedule.stops[next].place;
                (d.goal_lane, d.goal_distance) = (to.lane, to.distance);
                d.state &= !state::ARRIVED;
            }
        }
    }

    /// Finds the way for cars that have none, as many as a step has time for.
    fn find_routes(&mut self, cars: &mut [Car]) {
        let version = self.graph.version();
        let mut left = ROUTES_A_STEP;
        let count = cars.len();
        let first = if count == 0 {
            0
        } else {
            self.next_route % count
        };
        self.next_route = 0;
        for i in (first..count).chain(0..first) {
            let car = &mut cars[i];
            if car.obstacle {
                continue;
            }
            let d = &mut car.driver;
            if self.graph.lane(d.lane).is_none() {
                d.lane = NO_LANE;
                d.state |= state::LOST;
                car.route.clear();
                continue;
            }
            let goal = Place {
                lane: d.goal_lane,
                distance: d.goal_distance,
            };
            let sent = goal != car.routed;
            let broken = car.version != version
                && !(car.route.iter()).all(|&lane| self.graph.lane(lane).is_some());
            // New lanes may hold the way a lost one could not find.
            let lost = d.state & state::LOST != 0 && car.version != version;
            if !sent && !broken && !lost && car.route.first() == Some(&d.lane) {
                car.version = version;
                continue;
            }
            if goal.lane == NO_LANE {
                car.route.clear();
                car.route.push(d.lane);
                d.state &= !(state::LOST | state::ARRIVED);
            } else {
                if left == 0 {
                    // The next step begins here.
                    self.next_route = i;
                    break;
                }
                left -= 1;
                let from = Place {
                    lane: d.lane,
                    distance: d.distance,
                };
                d.state &= !(state::LOST | state::ARRIVED);
                match self.graph.route(from, goal, d.kinds, &self.busy) {
                    Some((lanes, _)) => car.route = lanes,
                    None => {
                        car.route = vec![d.lane];
                        d.state |= state::LOST;
                    }
                }
            }
            car.routed = goal;
            car.version = version;
        }
        // A wanderer picks its way one junction ahead.
        for car in cars.iter_mut() {
            if car.obstacle || car.driver.goal_lane != NO_LANE || car.route.is_empty() {
                continue;
            }
            while car.route.len() < 4 {
                let last = car.route[car.route.len() - 1];
                let Some(lane) = self.graph.lane(last) else {
                    break;
                };
                let ways: Vec<LaneId> = (lane.next.iter().copied())
                    .filter(|&n| {
                        (self.graph.lane(n)).is_some_and(|l| l.desc.kinds & car.driver.kinds != 0)
                    })
                    .collect();
                if ways.is_empty() {
                    break;
                }
                // One step of a xorshift.
                let mut s = car.seed | 1;
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                car.seed = s;
                car.route.push(ways[(s >> 8) as usize % ways.len()]);
            }
        }
    }

    /// Puts the cars in the order they are in along each lane.
    fn line_up(&mut self, cars: &[Car]) {
        self.spots.clear();
        self.spots.extend(
            (cars.iter().enumerate())
                .filter(|(_, c)| c.in_the_way())
                .map(|(i, car)| Spot {
                    lane: car.driver.lane,
                    distance: car.driver.distance,
                    car: i as u32,
                }),
        );
        self.spots.sort_unstable_by(|a, b| {
            (a.lane.cmp(&b.lane))
                .then(a.distance.total_cmp(&b.distance))
                .then(a.car.cmp(&b.car))
        });
        let slots = self.graph.slots();
        self.starts.clear();
        self.starts.resize(slots + 1, 0);
        self.busy.clear();
        self.busy.resize(slots, 0.0);
        self.turns.clear();
        self.turns.resize(slots, 0);
        self.passed.clear();
        self.passed.resize(slots, f32::INFINITY);
        for spot in &self.spots {
            self.starts[spot.lane as usize + 1] += 1;
            let d = &cars[spot.car as usize].driver;
            self.busy[spot.lane as usize] += d.length + d.gap;
        }
        for i in 1..self.starts.len() {
            self.starts[i] += self.starts[i - 1];
        }
        for (id, lane) in self.graph.lanes() {
            let full = &mut self.busy[id as usize];
            *full = (*full / lane.length()).min(1.0);
        }
        for car in cars {
            let d = &car.driver;
            let back = d.distance - d.length * 0.5;
            for (held, back) in [
                (
                    car.turn,
                    if car.turn == d.lane {
                        back
                    } else {
                        f32::NEG_INFINITY
                    },
                ),
                (
                    car.leaving,
                    back + self.graph.lane(car.leaving).map_or(0.0, Lane::length),
                ),
            ] {
                if held != NO_LANE && (held as usize) < slots {
                    self.turns[held as usize] += 1;
                    let passed = &mut self.passed[held as usize];
                    *passed = passed.min(back);
                }
            }
        }
    }

    /// The cars on a lane, from its start to its end.
    fn on(&self, lane: LaneId) -> &[Spot] {
        match self.starts.get(lane as usize + 1) {
            Some(&end) => &self.spots[self.starts[lane as usize] as usize..end as usize],
            None => &[],
        }
    }

    /// The first car on `lane` past `distance`, other than `me`.
    fn after(&self, lane: LaneId, distance: f32, me: u32) -> Option<Spot> {
        let on = self.on(lane);
        let i = on.partition_point(|s| (s.distance, s.car) <= (distance, me));
        on.get(i).copied()
    }

    /// Gives turns on crossings to the cars that come to them: first the lanes that go first and
    /// those that have waited long, then who is nearest.
    fn give_turns(&mut self, cars: &mut [Car], dt: f32) {
        struct Asks {
            rank: f32,
            arrives: f32,
            car: usize,
            lane: LaneId,
        }
        // A turn is given back by a car that finds its way closed and can still stop for it, as at
        // a light that changes, so it does not keep those whose light is green.
        for car in cars.iter_mut() {
            let (d, held) = (&car.driver, car.turn);
            let closed = held != d.lane && self.graph.lane(held).is_some_and(|l| !l.open);
            let Some(lane) = self.graph.lane(d.lane).filter(|_| closed) else {
                continue;
            };
            let left = lane.length() - d.distance - d.length * 0.5;
            if left > d.speed * d.speed / (2.0 * d.braking) + d.gap {
                car.turn = NO_LANE;
                let turns = &mut self.turns[held as usize];
                *turns -= 1;
                if *turns == 0 {
                    self.passed[held as usize] = f32::INFINITY;
                }
            }
        }
        // Only the first car of a lane may ask, and those right behind one that has its turn: a
        // turn held by a car that cannot get to the crossing would keep everyone waiting.
        let mut may_ask = vec![false; cars.len()];
        for line in self.spots.chunk_by(|a, b| a.lane == b.lane) {
            for spot in line.iter().rev() {
                may_ask[spot.car as usize] = true;
                let car = &cars[spot.car as usize];
                if car.obstacle || car.turn == NO_LANE || car.turn == car.driver.lane {
                    break;
                }
            }
        }
        let mut asking: Vec<Asks> = Vec::new();
        for (i, car) in cars.iter_mut().enumerate() {
            car.driver.state &= !state::WAITING;
            if car.obstacle || car.route.first() != Some(&car.driver.lane) {
                continue;
            }
            let d = &car.driver;
            let (Some(&next), Some(lane)) = (car.route.get(1), self.graph.lane(d.lane)) else {
                continue;
            };
            let Some(crossing) = self.graph.lane(next) else {
                continue;
            };
            if car.turn == next || lane.beside.contains(&next) || !may_ask[i] {
                continue;
            }
            let left = lane.length() - d.distance - d.length * 0.5;
            let stopping = d.speed * d.speed / (2.0 * d.braking) + d.speed * 2.0 + 4.0;
            if left > stopping {
                continue;
            }
            if !crossing.open {
                car.driver.state |= state::WAITING;
                continue;
            }
            if crossing.crossing.is_empty() {
                continue;
            }
            asking.push(Asks {
                rank: crossing.desc.priority as f32 + car.waited / PATIENCE,
                arrives: left.max(0.0) / d.speed.max(1.0),
                car: i,
                lane: next,
            });
        }
        asking.sort_by(|a, b| {
            (b.rank.total_cmp(&a.rank))
                .then(a.arrives.total_cmp(&b.arrives))
                .then(a.car.cmp(&b.car))
        });
        // Crossings someone who has waited is next on: nobody after them may take a turn there
        // that would keep them waiting.
        let mut promised: Vec<LaneId> = Vec::new();
        for ask in asking {
            let crossing = &self.graph.lane(ask.lane).expect("found above").crossing;
            let room = self.room_past(cars, ask.car);
            // Free of those yet to come, and of those not yet past where the two ways meet.
            let free = (crossing.iter()).all(|&l| {
                let other = self.graph.lane(l);
                self.passed[l as usize] > other.map_or(0.0, |other| other.clear_of(ask.lane))
            });
            let car = &mut cars[ask.car];
            if room && free && !crossing.iter().any(|l| promised.contains(l)) {
                car.turn = ask.lane;
                car.waited = 0.0;
                self.turns[ask.lane as usize] += 1;
                self.passed[ask.lane as usize] = f32::NEG_INFINITY;
                continue;
            }
            if room {
                promised.push(ask.lane);
            }
            if car.driver.speed < 1.0 {
                car.waited += dt;
            }
            car.driver.state |= state::WAITING;
        }
    }

    /// Whether a car that takes the crossing ahead has somewhere to go past it, so it does not
    /// stand in the way of the others.
    fn room_past(&self, cars: &[Car], car: usize) -> bool {
        let car = &cars[car];
        let Some(&past) = car.route.get(2) else {
            return true;
        };
        let Some(spot) = self.on(past).first() else {
            return true;
        };
        let last = &cars[spot.car as usize].driver;
        let free = spot.distance - last.length * 0.5 + last.speed * 3.0;
        // Those on their way there already need room as well.
        let coming: u32 = (self.graph.lane(past).iter().flat_map(|lane| &lane.before))
            .map(|&l| self.turns[l as usize])
            .sum();
        free >= (car.driver.length + car.driver.gap) * (1 + coming) as f32
    }

    /// What is ahead of a car on its way, as far as it has to look.
    fn ahead(&self, cars: &[Car], car: &Car, me: u32) -> (Ahead, f32) {
        let d = &car.driver;
        let stopping = d.speed * d.speed / (2.0 * d.braking);
        let sight = stopping + d.speed * 4.0 + 20.0;
        let mut nearest = Ahead {
            room: f32::INFINITY,
            speed: 0.0,
        };
        let mut limit = f32::INFINITY;
        let see = |room: f32, speed: f32, nearest: &mut Ahead| {
            if room < nearest.room {
                *nearest = Ahead { room, speed };
            }
        };
        // Metres from the car's middle to the start of the lane looked at.
        let mut to = -d.distance;
        let mut from = (d.distance, me);
        for (i, &id) in car.route.iter().enumerate() {
            let Some(lane) = self.graph.lane(id) else {
                see(to - d.length * 0.5, 0.0, &mut nearest);
                break;
            };
            let speed = lane.desc.speed * d.pace;
            limit = limit.min(match i {
                0 => speed,
                // Slow enough to be at that speed once there.
                _ => (speed * speed + 2.0 * d.braking * to.max(0.0)).sqrt(),
            });
            let last = i + 1 == car.route.len() && id == d.goal_lane;
            let goal = last && to + d.goal_distance >= -THERE;
            if goal {
                // Its middle comes to the goal; the gap kept to a car is not kept to a place.
                see(to + d.goal_distance + d.gap, 0.0, &mut nearest);
            }
            if let Some(spot) = self.after(id, from.0, from.1) {
                let other = &cars[spot.car as usize].driver;
                let back = to + spot.distance - other.length * 0.5;
                see(back - d.length * 0.5, other.speed, &mut nearest);
                break;
            }
            if goal {
                break;
            }
            let end = to + lane.length();
            let next = car.route.get(i + 1).copied();
            let barred = match next.and_then(|n| Some((n, self.graph.lane(n)?))) {
                // The way ends here, or it has yet to change lanes.
                None => true,
                Some((n, _)) if lane.beside.contains(&n) => true,
                Some((n, next)) => car.turn != n && (!next.open || !next.crossing.is_empty()),
            };
            if barred {
                see(end - d.length * 0.5 + d.gap * 0.5, 0.0, &mut nearest);
                break;
            }
            to = end;
            from = (f32::NEG_INFINITY, 0);
            if to > sight {
                break;
            }
        }
        (nearest, limit)
    }

    /// The acceleration a car would like: the Intelligent Driver Model.
    fn wish(&self, cars: &[Car], i: usize) -> f32 {
        let car = &cars[i];
        let d = &car.driver;
        if car.obstacle || d.lane == NO_LANE || d.state & state::ARRIVED != 0 {
            return 0.0;
        }
        let (ahead, limit) = self.ahead(cars, car, i as u32);
        follow(d, limit, &ahead)
    }

    /// Moves a car by what it wished, over the ends of the lanes it passes.
    fn advance(&self, car: &mut Car, wish: f32, dt: f32) {
        if car.obstacle || car.driver.lane == NO_LANE {
            return;
        }
        let d = &mut car.driver;
        if car.measured > NO_MEASURE {
            d.distance = car.measured;
        } else if d.state & state::ARRIVED == 0 {
            let speed = (d.speed + wish * dt).max(0.0);
            d.distance += (d.speed + speed) * 0.5 * dt;
            d.speed = speed;
        }
        while let Some(lane) = self.graph.lane(d.lane) {
            let (length, next) = (lane.length(), car.route.get(1).copied());
            if d.distance <= length {
                break;
            }
            let Some(next) = next.filter(|n| !lane.beside.contains(n)) else {
                d.distance = length;
                break;
            };
            if car.turn == d.lane {
                car.leaving = std::mem::replace(&mut car.turn, NO_LANE);
            }
            d.distance -= length;
            d.lane = next;
            car.route.remove(0);
        }
        // The turn is given up once its back is off the crossing.
        if car.leaving != NO_LANE && d.distance > d.length * 0.5 {
            car.leaving = NO_LANE;
        }
        let there = car.route.len() == 1
            && d.lane == d.goal_lane
            && (d.distance - d.goal_distance).abs() < THERE;
        if there && d.speed < 0.3 {
            d.state |= state::ARRIVED;
            d.speed = 0.0;
        } else if d.goal_lane == d.lane
            && car.route.len() == 1
            && d.distance > d.goal_distance + THERE
            && d.state & state::ARRIVED == 0
        {
            // Past it: round again.
            car.routed.lane = UNKNOWN;
        }
        // Back to the middle of the lane it changed to.
        let width = self.graph.lane(d.lane).map_or(3.0, |l| l.desc.width);
        let step = width * SIDEWAYS * dt * (d.speed * 0.25).min(1.0);
        d.side -= d.side.clamp(-step, step);
        car.settled += dt;
    }

    /// Moves cars into the lane beside them, where their route or a slow leader asks for it and
    /// there is room.
    fn change_lanes(&mut self, cars: &mut [Car], dt: f32) {
        // Who changed in this step, since the lanes are lined up as they were before it.
        let mut changed: Vec<(LaneId, f32, f32)> = Vec::new();
        for i in 0..cars.len() {
            let car = &cars[i];
            let d = &car.driver;
            if car.obstacle
                || d.state & (state::ARRIVED | state::LOST) != 0
                || !(self.tick + i as u64).is_multiple_of(CHANGE_EVERY)
            {
                continue;
            }
            let Some(lane) = self.graph.lane(d.lane).filter(|l| l.beside != [NO_LANE; 2]) else {
                continue;
            };
            let asked = (car.route.get(1).copied()).filter(|next| lane.beside.contains(next));
            let left = lane.length() - d.distance;
            let to = match asked {
                Some(next) => Some(next),
                None if car.settled > SETTLE && left > TOO_LATE && d.goal_lane != d.lane => {
                    let ahead = self.ahead(cars, car, i as u32).0;
                    let limit = lane.desc.speed * d.pace;
                    let slowed = ahead.room < 40.0 && ahead.speed < limit * 0.8;
                    let faster = |id: &LaneId| {
                        let Some(other) = self.graph.lane(*id) else {
                            return false;
                        };
                        let at = d.distance / lane.length() * other.length();
                        let free = self.after(*id, at, i as u32).is_none_or(|spot| {
                            let leads = cars[spot.car as usize].driver.speed;
                            spot.distance - at > 60.0 || leads > ahead.speed + 2.0
                        });
                        other.desc.kinds & d.kinds != 0 && !other.next.is_empty() && free
                    };
                    (slowed.then(|| lane.beside.iter().copied().find(faster))).flatten()
                }
                None => None,
            };
            let Some(to) = to else { continue };
            let Some(other) = self.graph.lane(to) else {
                continue;
            };
            let at = d.distance / lane.length() * other.length();
            // Nobody it would hit, and nobody made to brake hard for it.
            let half = d.length * 0.5;
            let on = self.on(to);
            let cut = on.partition_point(|s| s.distance <= at);
            let clear_ahead = on.get(cut).is_none_or(|spot| {
                let other = &cars[spot.car as usize].driver;
                let room = spot.distance - at - other.length * 0.5 - half;
                room > 1.0
                    && follow(
                        d,
                        limit_of(lane, d),
                        &Ahead {
                            room,
                            speed: other.speed,
                        },
                    ) > -4.0
            });
            let clear_behind = cut == 0 || {
                let spot = on[cut - 1];
                let other = &cars[spot.car as usize].driver;
                let room = at - spot.distance - other.length * 0.5 - half;
                let ahead = Ahead {
                    room,
                    speed: d.speed,
                };
                room > 1.0 && follow(other, f32::INFINITY, &ahead) > -4.0
            };
            let clear_now = (changed.iter())
                .all(|&(l, x, long)| l != to || (x - at).abs() > (long + d.length) * 0.5 + 4.0);
            if !(clear_ahead && clear_behind && clear_now) {
                continue;
            }
            // Which side it comes from, so it is drawn sliding over and not jumping.
            let (here, way) = lane.at(d.distance);
            let (there, _) = other.at(at);
            let right = ackee_core::math::Vec3::new(-way.z, 0.0, way.x);
            let side = (here - there).dot(right);
            changed.push((to, at, d.length));
            let car = &mut cars[i];
            car.driver.lane = to;
            car.driver.distance = at;
            car.driver.side += side;
            car.settled = dt;
            if asked.is_some() {
                car.route.remove(0);
            } else {
                // Another way on from here.
                car.route = vec![to];
                car.routed.lane = UNKNOWN;
                car.turn = NO_LANE;
            }
        }
    }
}

fn limit_of(lane: &crate::graph::Lane, d: &Driver) -> f32 {
    lane.desc.speed * d.pace
}

/// The Intelligent Driver Model: speeds up towards `limit`, and keeps its distance.
fn follow(d: &Driver, limit: f32, ahead: &Ahead) -> f32 {
    let limit = limit.max(0.1);
    let share = d.speed / limit;
    let free = if limit == f32::INFINITY {
        0.0
    } else if share <= 1.0 {
        1.0 - share * share * share * share
    } else {
        // Faster than it may be: slows comfortably, not as hard as the model would have it.
        ((1.0 - share) * limit / d.acceleration).max(-d.braking / d.acceleration)
    };
    let near = if ahead.room == f32::INFINITY {
        0.0
    } else {
        let closing =
            d.speed * (d.speed - ahead.speed) / (2.0 * (d.acceleration * d.braking).sqrt());
        let wanted = d.gap + (d.speed * d.headway + closing).max(0.0);
        let share = wanted / ahead.room.max(0.1);
        share * share
    };
    (d.acceleration * (free - near)).max(-PANIC)
}
