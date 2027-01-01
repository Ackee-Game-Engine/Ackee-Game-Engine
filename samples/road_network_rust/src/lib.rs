//! The road network sample (ABI 1.65) in Rust: the roads of a town from one file. The same as
//! samples/road_network_cpp.
//!
//! `Town` lays the network of `town.roads.ron` ([`Context::road_network_load`]) and then
//!
//! - flies the camera over it. Roads and junctions are built within `REACH` metres of it and taken
//!   away behind it; their lanes are there all along,
//! - puts a car on every lane ([`Context::road_network_lanes`]),
//! - finds a route from one corner of the town to the other, over roads that are not built, and
//! - draws the map: each road's line ([`Context::road_network_line`]), brighter where it is built,
//!   with the route and the cars on it.

use ackee::prelude::*;

/// How near the camera a road is built.
const REACH: f32 = 130.0;
/// Seconds the camera takes to cross the town.
const CROSSING: f32 = 9.0;
/// The map: its size on the screen, what it shows of the world, and pixels to a metre.
const MAP: Vec2 = Vec2::new(360.0, 232.0);
const SHOWN: Vec2 = Vec2::new(450.0, 290.0);
const SCALE: f32 = 0.8;

/// A road as the map has it.
#[derive(Debug)]
struct Drawn {
    id: u32,
    wide: bool,
    on_route: bool,
    line: Vec<Vec3>,
}

#[derive(Component, Debug, Default)]
pub struct Town {
    network: Option<Entity>,
    camera: Option<Entity>,
    cars: Vec<Entity>,
    map: Vec<Drawn>,
    seconds: f32,
}

impl Town {
    fn build(&mut self, ctx: &mut Context<'_>) -> Option<()> {
        let network = ctx.road_network_load("town.roads.ron", REACH)?;
        let roads = ctx.road_network_roads(network);
        let first = *ctx.road_network_lanes(network, roads.first()?.id).first()?;
        let last = *ctx.road_network_lanes(network, roads.last()?.id).first()?;
        let route = ctx.route_find(LanePlace::new(first, 5.0), LanePlace::new(last, 40.0), 1)?;
        ctx.set_global("route_seconds", f64::from(route.seconds));
        for (i, road) in roads.iter().enumerate() {
            let lanes = ctx.road_network_lanes(network, road.id);
            for (n, &lane) in lanes.iter().enumerate() {
                let car = ctx.spawn_prefab("prefabs/car.ron", &Transform::default());
                let profile = DriverProfile {
                    length: 4.0,
                    height: 0.55,
                    seed: (i * 8 + n) as u32 + 1,
                    ..Default::default()
                };
                let place = LanePlace::new(lane, 12.0 + 9.0 * n as f32);
                ctx.traffic_driver_add(car, place, &profile);
                self.cars.push(car);
            }
            self.map.push(Drawn {
                id: road.id,
                wide: road.map == 2,
                on_route: lanes.iter().any(|lane| route.lanes.contains(lane)),
                line: ctx.road_network_line(network, road.id, 0.0),
            });
        }
        let nodes = ctx.road_network_nodes(network);
        let crossings = nodes.iter().filter(|node| node.roads > 2).count();
        ctx.set_global("crossings", crossings as f64);
        self.camera = ctx.find_entity("Camera");
        self.network = Some(network);
        Some(())
    }

    /// Where the map shows a place, in whole pixels.
    fn on_map(corner: Vec2, at: Vec3) -> Vec2 {
        let (x, z) = (at.x + SHOWN.x / 2.0, at.z + SHOWN.y / 2.0);
        Vec2::new(
            corner.x + (x * SCALE).floor(),
            corner.y + (z * SCALE).floor(),
        )
    }

    fn draw(&self, ctx: &mut Context<'_>, network: Entity) {
        let screen = ctx.ui_screen_size();
        let corner = Vec2::new(screen.x - MAP.x - 20.0, screen.y - MAP.y - 20.0);
        let frame = Rect::new(corner.x - 6.0, corner.y - 6.0, MAP.x + 12.0, MAP.y + 12.0);
        ctx.ui_rect(frame, Color::rgba(0.03, 0.05, 0.08, 0.85));
        let built: Vec<bool> = (ctx.road_network_roads(network).iter())
            .map(|road| road.road.is_some())
            .collect();
        for (road, built) in self.map.iter().zip(built) {
            let color = match (road.on_route, built) {
                (true, _) => Color::rgb(0.2, 0.75, 1.0),
                (false, true) => Color::rgb(0.9, 0.9, 0.85),
                (false, false) => Color::rgb(0.35, 0.38, 0.42),
            };
            let size = if road.wide { 5.0 } else { 3.0 };
            for &at in &road.line {
                let at = Self::on_map(corner, at);
                ctx.ui_rect(Rect::new(at.x - 1.0, at.y - 1.0, size, size), color);
            }
        }
        for &car in &self.cars {
            if let Some(at) = ctx.transform_of(car) {
                let at = Self::on_map(corner, at.translation);
                let dot = Rect::new(at.x - 1.0, at.y - 1.0, 4.0, 4.0);
                ctx.ui_rect(dot, Color::rgb(1.0, 0.35, 0.2));
            }
        }
    }
}

impl Behaviour for Town {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if self.build(ctx).is_none() {
            ctx.log(LogLevel::Error, "the town has no roads");
        }
        let points: usize = self.map.iter().map(|road| road.line.len()).sum();
        let named = self.map.iter().map(|road| road.id).max().unwrap_or(0);
        ctx.set_global("map_points", points as f64);
        ctx.set_global("last_road", f64::from(named));
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let (Some(network), Some(camera)) = (self.network, self.camera) else {
            return;
        };
        self.seconds += dt;
        if let Some(mut place) = ctx.transform_of(camera) {
            let along = (self.seconds / CROSSING).min(1.0);
            let x = along * 300.0;
            place.translation.x = x - 150.0;
            ctx.set_transform_of(camera, &place);
        }
        if let Some(town) = ctx.get::<RoadNetwork>(network).copied() {
            ctx.set_global("roads", f64::from(town.roads));
            ctx.set_global("lanes", f64::from(town.lanes));
            ctx.set_global("metres", f64::from(town.length));
            ctx.set_global("built", f64::from(town.built));
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if let Some(network) = self.network {
            self.draw(ctx, network);
        }
    }
}

ackee::module!("road_network_rust", [Town]);
