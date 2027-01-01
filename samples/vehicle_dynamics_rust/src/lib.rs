//! The vehicle dynamics sample (ABI 1.66) in Rust: tyres, drivers and dents. The same as
//! samples/vehicle_dynamics_cpp.
//!
//! `Circuit` finds the quickest way round its route ([`Context::driving_line_set`]) and then
//!
//! - puts a post at the route's edges every few metres ([`Context::driving_line_at`]),
//! - sends three cars round it with drivers of their own ([`Context::driver_agent_set`]),
//! - puts soft tyres on a fourth and has it accelerate into a wall
//!   ([`Context::vehicle_set_controls`]), which dents it, and
//! - draws the line, green where it speeds up and red where it brakes, the cars on it, and how warm
//!   the fourth's tyres are and how hard its steering pulls.
//!
//! The system `hurt` runs when a vehicle was harmed (`vehicle.Damaged`), and `lost` when a part came
//! off (`deform.PartOff`).

use ackee::prelude::*;

/// The middle of the route, x and z.
const ROUTE: &[(f32, f32)] = &[
    (60.0, -22.0),
    (60.0, -11.0),
    (60.0, 0.0),
    (60.0, 11.0),
    (60.0, 22.0),
    (58.6, 28.9),
    (54.7, 34.7),
    (48.9, 38.6),
    (42.0, 40.0),
    (30.0, 40.0),
    (18.0, 40.0),
    (6.0, 40.0),
    (-6.0, 40.0),
    (-18.0, 40.0),
    (-30.0, 40.0),
    (-42.0, 40.0),
    (-48.9, 38.6),
    (-54.7, 34.7),
    (-58.6, 28.9),
    (-60.0, 22.0),
    (-60.0, 11.0),
    (-60.0, 0.0),
    (-60.0, -11.0),
    (-60.0, -22.0),
    (-58.6, -28.9),
    (-54.7, -34.7),
    (-48.9, -38.6),
    (-42.0, -40.0),
    (-31.0, -40.0),
    (-10.0, -38.0),
    (0.0, -32.0),
    (10.0, -32.0),
    (20.0, -38.0),
    (30.0, -40.0),
    (42.0, -40.0),
    (48.9, -38.6),
    (54.7, -34.7),
    (58.6, -28.9),
];
const DRIVERS: usize = 3;
/// Metres between the posts, and between the line's dots on the map.
const POSTS: f32 = 8.0;
const DOTS: f32 = 3.0;
/// The map: its size on the screen, what it shows of the world, and pixels to a metre.
const MAP: Vec2 = Vec2::new(300.0, 220.0);
const SHOWN: Vec2 = Vec2::new(150.0, 110.0);
const SCALE: f32 = 2.0;

/// What the systems count.
#[repr(C)]
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct Tally {
    pub hits: u32,
    pub parts: u32,
    pub broken: u32,
    pub worst: f32,
}

#[derive(Component, Debug, Default)]
pub struct Circuit {
    /// The drivers' cars, and the one that hits the wall.
    cars: Vec<Entity>,
    wheels: Vec<Entity>,
    length: f32,
    buoy: Option<Entity>,
    ready: bool,
    ticks: u32,
}

impl Circuit {
    /// Lets the buoy dent, pushes it in, takes its cap off, mends it and pushes it in again.
    fn dent_by_hand(&mut self, ctx: &mut Context<'_>) -> bool {
        let (Some(buoy), Some(cap)) = (self.buoy, ctx.find_entity("Cap")) else {
            return false;
        };
        let soft = DeformableProfile {
            deepest: 0.5,
            ..Default::default()
        };
        let part = DeformPart {
            mass: 2.0,
            half_extents: Vec3::new(0.2, 0.14, 0.2),
            ..Default::default()
        };
        let (at, push) = (Vec3::new(4.7, 0.9, -15.0), Vec3::new(-0.45, 0.0, 0.0));
        ctx.deformable_set(buoy, soft)
            && ctx.deformable_add_part(buoy, cap, part)
            && ctx.deform_dent(buoy, at, push, 0.8)
            && ctx.deform_part_off(cap)
            && ctx.deform_repair(buoy)
            && ctx.deform_dent(buoy, at, push, 0.8)
    }

    /// Once the cars are vehicles, which they are a step after they were spawned.
    fn ready(&mut self, ctx: &mut Context<'_>, car: Entity) -> bool {
        let me = ctx.entity();
        for i in 0..DRIVERS {
            let style = DriverStyle {
                skill: 0.95 - 0.15 * i as f32,
                seed: i as u32 + 1,
                ..Default::default()
            };
            if !ctx.driver_agent_set(self.cars[i], me, style) {
                return false;
            }
        }
        if !self.dent_by_hand(ctx) {
            return false;
        }
        let warm = TyreCondition {
            tread: 45.0,
            body: 40.0,
            pressure: 215.0,
            wear: 0.1,
        };
        ctx.vehicle_set_tyre(car, None, "soft.tyre.ron")
            && ctx.vehicle_tyre_set_condition(car, Some(2), warm)
            && ctx.vehicle_set_substeps(car, 12)
            && ctx.vehicle_set_aero_surface(car, 0, 9.0)
    }

    fn car(&mut self, ctx: &mut Context<'_>, at: Vec3, turned: bool) {
        let place = Transform {
            translation: at,
            rotation: if turned {
                Quat::from_xyzw(0.0, 1.0, 0.0, 0.0)
            } else {
                Quat::IDENTITY
            },
            ..Transform::default()
        };
        let car = ctx.spawn_prefab("prefabs/car.ron", &place);
        for _ in 0..4 {
            let wheel = ctx.spawn_prefab("prefabs/wheel.ron", &Transform::default());
            self.wheels.push(wheel);
        }
        self.cars.push(car);
    }

    /// Where the map shows a place, in whole pixels.
    fn on_map(corner: Vec2, at: Vec3) -> Vec2 {
        let (x, z) = (at.x + SHOWN.x / 2.0, at.z + SHOWN.y / 2.0);
        Vec2::new(
            corner.x + (x * SCALE).floor(),
            corner.y + (z * SCALE).floor(),
        )
    }
}

impl Behaviour for Circuit {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        let route: Vec<RoutePoint> = (ROUTE.iter())
            .map(|&(x, z)| RoutePoint {
                position: Vec3::new(x, 0.0, z),
                left: 5.0,
                right: 5.0,
                ..Default::default()
            })
            .collect();
        let pace = LinePace {
            grip: 0.85,
            accelerate: 4.0,
            brake: 7.0,
            top: 40.0,
            margin: 1.5,
            ..Default::default()
        };
        if !ctx.driving_line_set(me, &route, true, pace) {
            ctx.log(LogLevel::Error, "the route makes no line");
            return;
        }
        let mut along = 0.0;
        while let Some(place) = ctx.driving_line_at(me, along) {
            if place.distance < along {
                break;
            }
            self.length = along;
            for side in [-place.left, place.right] {
                let (x, z) = (-place.heading.z * side, place.heading.x * side);
                let (x, z) = (place.position.x + x, place.position.z + z);
                let post = Transform {
                    translation: Vec3::new(x, 0.4, z),
                    scale: Vec3::new(0.3, 0.8, 0.3),
                    ..Transform::default()
                };
                ctx.spawn_prefab("prefabs/post.ron", &post);
            }
            along += POSTS;
        }
        for i in 0..DRIVERS {
            let z = 16.0 - 9.0 * i as f32;
            self.car(ctx, Vec3::new(60.0, 0.9, z), true);
        }
        self.car(ctx, Vec3::new(1.5, 0.9, 30.0), false);
        let beside = Transform {
            translation: Vec3::new(4.0, 0.7, -15.0),
            scale: Vec3::splat(1.4),
            ..Transform::default()
        };
        self.buoy = Some(ctx.spawn_prefab("prefabs/buoy.ron", &beside));
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let Some(&car) = self.cars.last() else {
            return;
        };
        if !self.ready {
            self.ready = self.ready(ctx, car);
            return;
        }
        self.ticks += 1;
        if self.ticks == 300 {
            // The last driver has had enough, and rolls on.
            ctx.driver_agent_remove(self.cars[DRIVERS - 1]);
        }
        if let Some(at) = ctx.transform_of(self.cars[0])
            && let Some((along, aside)) =
                ctx.driving_line_nearest(ctx.entity(), at.translation, None)
        {
            ctx.set_global("along", f64::from(along));
            ctx.set_global("aside", f64::from(aside));
        }
        let hit = ctx.get::<DeformableMesh>(car).is_some_and(|d| d.dents > 0);
        let controls = VehicleControls {
            throttle: if hit { 0.0 } else { 1.0 },
            brake: if hit { 1.0 } else { 0.0 },
            ..Default::default()
        };
        ctx.vehicle_set_controls(car, controls);
        if let Some(tyre) = ctx.vehicle_tyre(car, 2) {
            ctx.set_global("tread", f64::from(tyre.tread));
            ctx.set_global("wear", f64::from(tyre.wear));
        }
        if let Some(damage) = ctx.get::<VehicleDamage>(car).copied() {
            ctx.set_global("aero_harm", f64::from(damage.aero));
        }
        if let Some(mesh) = ctx.get::<DeformableMesh>(car).copied() {
            ctx.set_global("dents", f64::from(mesh.dents));
            ctx.set_global("parts_off", f64::from(mesh.parts_off));
        }
        if let Some(drive) = ctx.get::<Drivetrain>(car).copied() {
            ctx.set_global("rpm", f64::from(drive.rpm));
        }
        if let Some(line) = ctx.get::<DrivingLine>(ctx.entity()).copied() {
            ctx.set_global("line_seconds", f64::from(line.seconds));
        }
        for (i, name) in ["first", "second", "third"].into_iter().enumerate() {
            if let Some(driver) = ctx.get::<DriverAgent>(self.cars[i]).copied() {
                ctx.set_global(name, f64::from(driver.distance));
            }
        }
        if let Some(tally) = ctx.resource::<Tally>().copied() {
            ctx.set_global("hits", f64::from(tally.hits));
            ctx.set_global("parts", f64::from(tally.parts));
            ctx.set_global("broken", f64::from(tally.broken));
            ctx.set_global("worst", f64::from(tally.worst));
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        for (i, &body) in self.wheels.iter().enumerate() {
            let Some(wheel) = ctx.vehicle_wheel(self.cars[i / 4], (i % 4) as u32) else {
                continue;
            };
            let place = Transform {
                translation: wheel.position,
                rotation: wheel.rotation,
                scale: Vec3::new(0.3, 0.7, 0.7),
            };
            ctx.set_transform_of(body, &place);
        }

        let screen = ctx.ui_screen_size();
        let corner = Vec2::new(screen.x - MAP.x - 20.0, screen.y - MAP.y - 20.0);
        let back = Color::rgba(0.03, 0.05, 0.08, 0.85);
        ctx.ui_rect(Rect::new(corner.x, corner.y, MAP.x, MAP.y), back);
        let mut along = 0.0;
        while along <= self.length {
            let Some(place) = ctx.driving_line_at(ctx.entity(), along) else {
                break;
            };
            let color = if place.gains < -1.0 {
                Color::rgb(1.0, 0.25, 0.2)
            } else if place.gains > 1.0 {
                Color::rgb(0.3, 0.9, 0.35)
            } else {
                Color::rgb(0.9, 0.85, 0.3)
            };
            let at = Self::on_map(corner, place.position);
            ctx.ui_rect(Rect::new(at.x - 1.0, at.y - 1.0, 3.0, 3.0), color);
            along += DOTS;
        }
        for &car in &self.cars {
            if let Some(at) = ctx.transform_of(car) {
                let at = Self::on_map(corner, at.translation);
                let dot = Rect::new(at.x - 3.0, at.y - 3.0, 7.0, 7.0);
                ctx.ui_rect(dot, Color::WHITE);
            }
        }

        let Some(&car) = self.cars.last() else {
            return;
        };
        let foot = screen.y - 30.0;
        ctx.ui_rect(Rect::new(20.0, foot - 170.0, 190.0, 190.0), back);
        for wheel in 0..4u8 {
            let Some(tyre) = ctx.vehicle_tyre(car, u32::from(wheel)) else {
                continue;
            };
            let high = (tyre.tread * 1.5).floor().clamp(0.0, 150.0);
            let bar = Rect::new(32.0 + 30.0 * f32::from(wheel), foot - high, 22.0, high);
            ctx.ui_rect(bar, Color::rgb(0.95, 0.55, 0.15));
        }
        let pull = (ctx.vehicle_steering_force(car).abs() * 10.0).floor();
        let high = pull.clamp(2.0, 150.0);
        let bar = Rect::new(168.0, foot - high, 22.0, high);
        ctx.ui_rect(bar, Color::rgb(0.3, 0.7, 1.0));
    }
}

#[system(stage = fixed_update, after = "vehicle state", on_event = "vehicle.Damaged")]
fn hurt(events: Events, mut tally: ResMut<Tally>) {
    for hit in events.iter().filter_map(|e| e.data::<VehicleDamaged>()) {
        tally.hits += 1;
        tally.worst = tally.worst.max(hit.harm);
    }
}

#[system(stage = fixed_update, after = "deform", on_event = "deform.PartOff")]
fn lost(events: Events, mut tally: ResMut<Tally>) {
    for part in events.iter().filter_map(|e| e.data::<DeformPartOff>()) {
        tally.parts += 1;
        tally.broken += part.broken;
    }
}

ackee::module!("vehicle_dynamics_rust", [Circuit], resources: [Tally], systems: [hurt, lost]);
