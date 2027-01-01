//! The traffic sample (ABI 1.63) in Rust: lanes and the traffic on them. The same as
//! samples/traffic_cpp.
//!
//! `Town` builds four roads and the crossing between them, then lays two lanes on each
//! ([`Context::lanes_from_road`]), the ways over the crossing ([`Context::lanes_join`]) and a turn
//! back at each far end ([`Context::lane_connect`]). On them it puts
//!
//! - cars that wander ([`Context::traffic_driver_add`]), and one that is sent to a place and then
//!   on to the next ([`Context::traffic_driver_go`]),
//! - a bus with a timetable ([`Context::timetable_add`]), on lanes that cars share, and
//! - a light: it closes the ways over the crossing from the west and the east, then those from the
//!   north and the south ([`Context::lane_set_open`]).
//!
//! The system `counts` adds up how the drivers are getting on, from a query for
//! [`TrafficDriver`]. With `physics` set, cars that near the camera are driven by the physics.

use ackee::prelude::*;

/// Where the roads meet.
const MIDDLE: (f32, f32) = (-290.0, 0.0);
/// Who a lane is for. The bits are the game's own.
const CAR: u32 = 1;
const BUS: u32 = 2;
/// Seconds each half of the light is green.
const LIGHT: f32 = 12.0;
const CARS: u32 = 10;

#[derive(Component, Debug, Default)]
pub struct Town {
    /// Metres from the camera within which the physics drives the cars.
    #[property]
    physics: f32,
    built: bool,
    /// The lanes into the crossing and out of it, west, east, north and south.
    into: Vec<LaneId>,
    out: Vec<LaneId>,
    /// The ways over the crossing from the west and the east, and from the north and the south.
    light: [Vec<LaneId>; 2],
    errand: Option<Entity>,
    errands: usize,
    bus: Option<Entity>,
    seconds: f32,
}

impl Town {
    fn build(&mut self, ctx: &mut Context<'_>) -> Option<()> {
        let (x, z) = MIDDLE;
        let level = ctx.terrain_height_at(x, z)? + 0.2;
        // From the crossing outwards: west, east, north and south.
        let paths = [
            [(-16.0, 0.0), (-50.0, 4.0), (-95.0, 16.0)],
            [(16.0, 0.0), (55.0, -6.0), (95.0, -20.0)],
            [(0.0, -16.0), (4.0, -55.0), (18.0, -95.0)],
            [(0.0, 16.0), (-4.0, 50.0), (-10.0, 90.0)],
        ];
        let profile = RoadProfile::kerbed(8.0, 1.5, 0.15);
        let mut roads = Vec::new();
        for path in paths {
            let points: Vec<RoadPoint> = (path.iter())
                .map(|&(dx, dz)| Vec3::new(x + dx, level, z + dz).into())
                .collect();
            roads.push(ctx.road_build(&points, &profile)?);
        }
        let junction = ctx.road_junction_build(&roads, &[], 0, 0.4, true)?;
        let lanes = RoadLanes {
            lane: LaneProfile {
                kinds: CAR | BUS,
                width: 3.4,
                speed: 12.0,
                priority: 0,
            },
            ..Default::default()
        };
        for road in roads {
            let laid = ctx.lanes_from_road(road, &lanes);
            let [out, into] = laid[..] else {
                return None;
            };
            // Round at the road's far end, and back.
            ctx.lane_connect(out, into, 4.0, 0);
            self.out.push(out);
            self.into.push(into);
        }
        let ways = ctx.lanes_join(junction, 7.0);
        ctx.set_global("ways", f64::from(ways));
        // A lane is closed where it is entered, so a light on a road closes the ways on from it:
        // the middle one of each route over the crossing.
        for (i, &into) in self.into.iter().enumerate() {
            let here = LanePlace::new(into, 0.0);
            for (o, &out) in self.out.iter().enumerate() {
                if i != o
                    && let Some(route) = ctx.route_find(here, LanePlace::new(out, 1.0), CAR)
                {
                    self.light[i / 2].extend(route.lanes.get(1));
                }
            }
        }
        Some(())
    }

    /// Cars, one on an errand, and a bus that calls in the north and the south.
    fn people(&mut self, ctx: &mut Context<'_>) {
        for i in 0..CARS {
            let lane = self.out[i as usize % self.out.len()];
            let place = LanePlace::new(lane, 12.0 + 14.0 * (i / 4) as f32);
            let car = ctx.spawn_prefab("prefabs/traffic_car.ron", &Transform::default());
            let profile = DriverProfile {
                kinds: CAR,
                length: 4.0,
                height: 0.75,
                seed: i + 1,
                ..Default::default()
            };
            ctx.traffic_driver_add(car, place, &profile);
            if i == 0 {
                self.errand = Some(car);
            }
        }
        let bus = ctx.spawn_prefab("prefabs/traffic_bus.ron", &Transform::default());
        let profile = DriverProfile {
            kinds: BUS,
            length: 10.0,
            height: 1.4,
            pace: 0.8,
            acceleration: 1.0,
            ..Default::default()
        };
        let stops = [
            (LanePlace::new(self.out[2], 60.0), 2.0),
            (LanePlace::new(self.out[3], 50.0), 2.0),
        ];
        ctx.traffic_driver_add(bus, LanePlace::new(self.into[2], 20.0), &profile);
        if let Some(table) = ctx.timetable_add(&stops, 10.0) {
            ctx.traffic_driver_keep(bus, table, 1);
        }
        self.bus = Some(bus);
        ctx.traffic_set_physics(self.physics);
    }
}

impl Behaviour for Town {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !ctx.has_traffic() {
            return;
        }
        if !self.built {
            // The ground streams in over the first frames.
            self.built = self.build(ctx).is_some();
            if self.built {
                self.people(ctx);
            }
            return;
        }
        let green = (self.seconds / LIGHT) as usize % 2;
        self.seconds += dt;
        for (half, ways) in self.light.iter().enumerate() {
            for &way in ways {
                ctx.lane_set_open(way, half == green);
            }
        }
        // The errand: round the far ends of the roads, one after another.
        if let Some(car) = self.errand
            && (ctx.get::<TrafficDriver>(car)).is_some_and(|d| d.goal_lane == 0 || d.arrived())
        {
            self.errands += 1;
            let lane = self.out[self.errands % self.out.len()];
            ctx.traffic_driver_go(car, Some(LanePlace::new(lane, 70.0)));
            ctx.set_global("errands", self.errands as f64);
        }
        if let Some(bus) = self.bus
            && let Some(route) = ctx.get::<ScheduledRoute>(bus)
        {
            ctx.set_global("bus_stop", f64::from(route.stop));
        }
        if let Some(count) = ctx.resource::<Count>().copied() {
            ctx.set_global("drivers", f64::from(count.drivers));
            ctx.set_global("metres", f64::from(count.metres));
            ctx.set_global("waited", f64::from(count.waited));
            ctx.set_global("lost", f64::from(count.lost));
        }
    }
}

/// How the traffic is getting on.
#[repr(C)]
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct Count {
    drivers: u32,
    lost: u32,
    /// Driven by all of them together.
    metres: f32,
    /// Seconds stood at the crossing.
    waited: f32,
}

#[system(stage = fixed_update)]
fn counts(ctx: &SystemCtx, mut count: ResMut<Count>, mut drivers: Query<&TrafficDriver>) {
    (count.drivers, count.lost) = (0, 0);
    let dt = ctx.delta_seconds();
    for driver in drivers.iter() {
        count.drivers += 1;
        count.lost += u32::from(driver.lost());
        count.metres += driver.speed * dt;
        count.waited += if driver.waiting() { dt } else { 0.0 };
    }
}

ackee::module!("traffic_rust", [Town], resources: [Count], systems: [counts]);
