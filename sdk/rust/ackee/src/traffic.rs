//! Lanes and the traffic on them (ABI 1.63, ADR 0164).
//!
//! - [`Context::lane_add`] lays a one-way lane, [`Context::lanes_from_road`] the lanes of a road,
//!   and [`Context::lanes_join`] the ways over a junction. [`Context::lane_connect`] joins any two.
//! - [`Context::route_find`] finds the quickest way between two places.
//! - [`Context::traffic_driver_add`] has an entity drive, [`Context::traffic_driver_go`] sends it
//!   somewhere, and [`Context::timetable_add`] with [`Context::traffic_driver_keep`] has it call
//!   at stops round and round.
//!
//! What a lane is for is the game's to say: its `kinds` are bits with the game's own meaning, so
//! cars, trams and boats can share a world and keep to their own lanes. Drivers are entities with
//! the [`TrafficDriver`](crate::TrafficDriver) query term, and the rule `traffic` moves them. On an
//! older host every call answers `false`, `None` or nothing and does nothing.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// A lane's name. They are not used again, so one kept after its lane has gone names nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LaneId(pub u32);

impl LaneId {
    fn some(id: u32) -> Option<Self> {
        (id != 0).then_some(Self(id))
    }
}

/// A timetable's number ([`Context::timetable_add`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timetable(pub u32);

/// A place on a lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LanePlace {
    pub lane: LaneId,
    /// Metres from the lane's start.
    pub distance: f32,
}

impl LanePlace {
    pub fn new(lane: LaneId, distance: f32) -> Self {
        Self { lane, distance }
    }

    fn raw(self) -> AckeeLanePlace {
        AckeeLanePlace {
            lane: self.lane.0,
            distance: self.distance,
        }
    }
}

/// What a lane is like ([`Context::lane_add`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneProfile {
    /// Who may use it, as bits with the game's own meaning.
    pub kinds: u32,
    pub width: f32,
    /// Metres a second drivers keep to.
    pub speed: f32,
    /// Who goes first where lanes cross: the greater.
    pub priority: i32,
}

impl Default for LaneProfile {
    fn default() -> Self {
        Self {
            kinds: 1,
            width: 3.5,
            speed: 14.0,
            priority: 0,
        }
    }
}

/// The lanes of a road ([`Context::lanes_from_road`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadLanes {
    /// Lanes the way the road was built, and the other way; 8 of each at most.
    pub forward: u32,
    pub backward: u32,
    /// Metres between the two directions.
    pub median: f32,
    /// Traffic keeps to the left of the road.
    pub keep_left: bool,
    pub lane: LaneProfile,
}

impl Default for RoadLanes {
    fn default() -> Self {
        Self {
            forward: 1,
            backward: 1,
            median: 0.0,
            keep_left: false,
            lane: LaneProfile::default(),
        }
    }
}

/// A lane at a place along it ([`Context::lane_state`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneState {
    pub position: Vec3,
    /// The way it goes there.
    pub heading: Vec3,
    pub length: f32,
    pub width: f32,
    pub speed: f32,
    /// How full it is, 0 to 1.
    pub busy: f32,
    pub kinds: u32,
    /// Drivers may enter it.
    pub open: bool,
    /// It is a way over a junction.
    pub connector: bool,
}

/// The quickest way between two places ([`Context::route_find`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// The lanes in the order they are driven.
    pub lanes: Vec<LaneId>,
    pub seconds: f32,
}

/// How a driver drives ([`Context::traffic_driver_add`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriverProfile {
    /// Which lanes it may use.
    pub kinds: u32,
    pub length: f32,
    /// How high the entity stands over the lane, in metres.
    pub height: f32,
    /// A share of each lane's speed it drives at.
    pub pace: f32,
    /// Metres a second squared it speeds up by, and slows comfortably by.
    pub acceleration: f32,
    pub braking: f32,
    /// Seconds it keeps behind the one in front, and metres between them when they stand.
    pub headway: f32,
    pub gap: f32,
    /// Once it has arrived it is out of others' way, as if parked.
    pub pulls_over: bool,
    /// What the ways it wanders are picked by.
    pub seed: u32,
}

impl Default for DriverProfile {
    fn default() -> Self {
        Self {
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

impl Context<'_> {
    /// Whether the host has the ABI 1.63 calls.
    pub fn has_traffic(&self) -> bool {
        self.api().abi_minor >= ACKEE_TRAFFIC_MINOR
    }

    /// Adds a one-way lane through `points`, in the order they are driven. `None` for fewer than 2
    /// points apart or more than 4,096, no width, speed or kinds, and on an older host.
    pub fn lane_add(&mut self, points: &[Vec3], profile: &LaneProfile) -> Option<LaneId> {
        if !self.has_traffic() {
            return None;
        }
        let points: Vec<AckeeVec3> = points.iter().copied().map(raw).collect();
        let desc = AckeeLaneDesc {
            struct_size: size_of::<AckeeLaneDesc>() as u32,
            kinds: profile.kinds,
            width: profile.width,
            speed: profile.speed,
            priority: profile.priority,
        };
        LaneId::some(host_call!(
            self,
            lane_add,
            points.as_ptr(),
            u32::try_from(points.len()).ok()?,
            &desc
        ))
    }

    /// Lays lanes along a road of [`Context::road_build`] and answers them: first those that go the
    /// way the road was built, from its middle outwards, then those that come back. They go with
    /// the road.
    pub fn lanes_from_road(&mut self, road: Entity, lanes: &RoadLanes) -> Vec<LaneId> {
        if !self.has_traffic() {
            return Vec::new();
        }
        let desc = AckeeRoadLanes {
            struct_size: size_of::<AckeeRoadLanes>() as u32,
            flags: if lanes.keep_left {
                ACKEE_LANES_KEEP_LEFT
            } else {
                0
            },
            kinds: lanes.lane.kinds,
            forward: lanes.forward,
            backward: lanes.backward,
            width: lanes.lane.width,
            median: lanes.median,
            speed: lanes.lane.speed,
            priority: lanes.lane.priority,
        };
        let mut out = [0u32; 16];
        let count = host_call!(self, lanes_from_road, road.0, &desc, out.as_mut_ptr(), 16);
        out.iter()
            .take(count as usize)
            .copied()
            .map(LaneId)
            .collect()
    }

    /// Connects the lanes that end at a junction of [`Context::road_junction_build`] with those that
    /// leave it, none back into the road it came by, and answers how many ways were laid. They are
    /// driven at `speed`, and go with the junction.
    pub fn lanes_join(&mut self, junction: Entity, speed: f32) -> u32 {
        match self.has_traffic() {
            true => host_call!(self, lanes_join, junction.0, speed),
            false => 0,
        }
    }

    /// Lets drivers go from the end of one lane into another, over a curved way laid between them
    /// where they are apart. Where ways cross, drivers take turns, the greater `priority` first.
    /// Answers the lane driven after `from`.
    pub fn lane_connect(
        &mut self,
        from: LaneId,
        to: LaneId,
        speed: f32,
        priority: i32,
    ) -> Option<LaneId> {
        if !self.has_traffic() {
            return None;
        }
        LaneId::some(host_call!(
            self,
            lane_connect,
            from.0,
            to.0,
            speed,
            priority
        ))
    }

    /// Lets drivers change between two lanes that go the same way side by side.
    pub fn lanes_beside(&mut self, a: LaneId, b: LaneId) -> bool {
        self.has_traffic() && host_call!(self, lanes_beside, a.0, b.0)
    }

    /// Takes a lane away, with the ways over junctions that led into and out of it.
    pub fn lane_remove(&mut self, lane: LaneId) -> bool {
        self.has_traffic() && host_call!(self, lane_remove, lane.0)
    }

    /// Opens a lane, or closes it to drivers not yet on it: a red light, a barrier, works.
    pub fn lane_set_open(&mut self, lane: LaneId, open: bool) -> bool {
        self.has_traffic() && host_call!(self, lane_set_open, lane.0, open)
    }

    /// Sets the speed drivers keep to on a lane, in metres a second.
    pub fn lane_set_speed(&mut self, lane: LaneId, speed: f32) -> bool {
        self.has_traffic() && host_call!(self, lane_set_speed, lane.0, speed)
    }

    /// What a lane is like `distance` metres from its start. `None` once it has gone.
    pub fn lane_state(&self, lane: LaneId, distance: f32) -> Option<LaneState> {
        let mut out = AckeeLaneState::default();
        let found = self.has_traffic() && host_call!(self, lane_state, lane.0, distance, &mut out);
        found.then(|| LaneState {
            position: vec3(out.position),
            heading: vec3(out.heading),
            length: out.length,
            width: out.width,
            speed: out.speed,
            busy: out.busy,
            kinds: out.kinds,
            open: out.flags & ACKEE_LANE_OPEN != 0,
            connector: out.flags & ACKEE_LANE_CONNECTOR != 0,
        })
    }

    /// The place nearest `position` within `reach` metres on a lane any of `kinds` may use, and
    /// that goes roughly along `heading`, where one is given.
    pub fn lane_nearest(
        &self,
        position: Vec3,
        heading: Option<Vec3>,
        reach: f32,
        kinds: u32,
    ) -> Option<LanePlace> {
        let mut out = AckeeLanePlace::default();
        let heading = heading.map_or_else(AckeeVec3::default, raw);
        let found = self.has_traffic()
            && host_call!(
                self,
                lane_nearest,
                raw(position),
                heading,
                reach,
                kinds,
                &mut out
            );
        found.then(|| LanePlace::new(LaneId(out.lane), out.distance))
    }

    /// The quickest way from one place to another for any of `kinds`, round lanes that are full.
    /// `None` where there is none.
    pub fn route_find(&self, from: LanePlace, to: LanePlace, kinds: u32) -> Option<Route> {
        if !self.has_traffic() {
            return None;
        }
        let mut lanes = vec![0u32; 64];
        let mut seconds = 0.0;
        // Once more where the first guess at its length was short.
        for _ in 0..2 {
            let count = host_call!(
                self,
                route_find,
                from.raw(),
                to.raw(),
                kinds,
                lanes.as_mut_ptr(),
                lanes.len() as u32,
                &mut seconds
            ) as usize;
            let short = count > lanes.len();
            lanes.resize(count, 0);
            if !short {
                break;
            }
        }
        (!lanes.is_empty()).then(|| Route {
            lanes: lanes.into_iter().map(LaneId).collect(),
            seconds,
        })
    }

    /// Has an entity without a parent drive along the lanes from `place`. It wanders until it is
    /// sent somewhere. One that drives already is put there.
    pub fn traffic_driver_add(
        &mut self,
        entity: Entity,
        place: LanePlace,
        profile: &DriverProfile,
    ) -> bool {
        let desc = AckeeTrafficDriverDesc {
            struct_size: size_of::<AckeeTrafficDriverDesc>() as u32,
            flags: if profile.pulls_over {
                ACKEE_TRAFFIC_PULL_OVER
            } else {
                0
            },
            kinds: profile.kinds,
            seed: profile.seed,
            length: profile.length,
            height: profile.height,
            pace: profile.pace,
            acceleration: profile.acceleration,
            braking: profile.braking,
            headway: profile.headway,
            gap: profile.gap,
        };
        self.has_traffic() && host_call!(self, traffic_driver_add, entity.0, place.raw(), &desc)
    }

    /// Takes an entity out of the traffic and leaves it where it is.
    pub fn traffic_driver_remove(&mut self, entity: Entity) -> bool {
        self.has_traffic() && host_call!(self, traffic_driver_remove, entity.0)
    }

    /// Sends a driver to a place by the quickest way, off any timetable; to nowhere in particular
    /// with `None`.
    pub fn traffic_driver_go(&mut self, entity: Entity, place: Option<LanePlace>) -> bool {
        let place = place.map_or_else(AckeeLanePlace::default, LanePlace::raw);
        self.has_traffic() && host_call!(self, traffic_driver_go, entity.0, place)
    }

    /// Makes a timetable: places called at one after another, round and round, each with the least
    /// seconds to stand there. Drivers leave a stop at least `headway` seconds after the one
    /// before them.
    pub fn timetable_add(&mut self, stops: &[(LanePlace, f32)], headway: f32) -> Option<Timetable> {
        if !self.has_traffic() {
            return None;
        }
        let stops: Vec<AckeeTrafficStop> = (stops.iter())
            .map(|&(place, dwell)| AckeeTrafficStop {
                place: place.raw(),
                dwell,
            })
            .collect();
        let count = u32::try_from(stops.len()).ok()?;
        let made = host_call!(self, timetable_add, stops.as_ptr(), count, headway);
        (made != 0).then_some(Timetable(made))
    }

    /// Has a driver keep a timetable from the stop `first` on, counted from 0. It has the
    /// [`ScheduledRoute`](crate::ScheduledRoute) query term from then on.
    pub fn traffic_driver_keep(&mut self, entity: Entity, table: Timetable, first: u32) -> bool {
        self.has_traffic() && host_call!(self, traffic_driver_keep, entity.0, table.0, first)
    }

    /// Has drivers that are vehicles moved by the physics within `reach` metres of an active
    /// camera; none at 0, as it starts.
    pub fn traffic_set_physics(&mut self, reach: f32) -> bool {
        self.has_traffic() && host_call!(self, traffic_set_physics, reach)
    }
}
