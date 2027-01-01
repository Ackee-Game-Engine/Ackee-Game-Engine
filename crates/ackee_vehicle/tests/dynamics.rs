//! A whole vehicle on a plane: it stands, goes, stops, turns, warms, wears and is harmed as its
//! description says, the same every time and much the same in few steps or many.

use ackee_core::math::{Mat3, Quat, Vec3};
use ackee_scene::vehicle::VehicleDesc;
use ackee_scene::vehicle_dynamics::{
    AeroDesc, AeroSurfaceDesc, AxleDesc, DamageDesc, DifferentialDesc, DifferentialKind,
    DynamicsDesc, GearboxKind, SurfaceMaterial, TyreDesc,
};
use ackee_vehicle::driver::{Body, Driver, Progress, Steers, drive};
use ackee_vehicle::line::{Line, Pace, RoutePoint};
use ackee_vehicle::{Chassis, Controls, Ground, Spec, State, Under, impact, solve, wear};

const STEP: f32 = 1.0 / 60.0;
const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);

struct Plane {
    normal: Vec3,
    surface: SurfaceMaterial,
    wetness: f32,
}

impl Default for Plane {
    fn default() -> Self {
        Self {
            normal: Vec3::Y,
            surface: SurfaceMaterial::default(),
            wetness: 0.0,
        }
    }
}

impl Ground for Plane {
    fn under(&self, _: usize, mount: Vec3, down: Vec3, reach: f32) -> Option<Under> {
        let far = -mount.dot(self.normal) / down.dot(self.normal);
        (far >= 0.0 && far < reach + 1.0).then(|| Under {
            point: mount + down * far,
            normal: self.normal,
            surface: self.surface,
            wetness: self.wetness,
        })
    }
}

struct Car {
    desc: VehicleDesc,
    tyres: Vec<TyreDesc>,
    state: State,
    body: Chassis,
    ground: Plane,
    wears: bool,
}

const MASS: f32 = 1_300.0;

fn car(edit: impl FnOnce(&mut DynamicsDesc)) -> Car {
    let mut dynamics = DynamicsDesc::default();
    edit(&mut dynamics);
    let desc = VehicleDesc {
        dynamics: Some(dynamics),
        ..VehicleDesc::default()
    };
    let inertia = Vec3::new(1_700.0, 2_000.0, 500.0);
    let state = State::new(
        &Spec::new(&desc, desc.dynamics.as_ref().unwrap(), &[]),
        20.0,
    );
    Car {
        tyres: Vec::new(),
        state,
        body: Chassis {
            position: Vec3::new(0.0, 0.72, 0.0),
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            spin: Vec3::ZERO,
            centre: Vec3::new(0.0, 0.62, 0.0),
            mass: MASS,
            inverse_inertia: Mat3::from_diagonal(inertia.recip()),
        },
        ground: Plane::default(),
        wears: true,
        desc,
    }
}

impl Car {
    fn run(&mut self, seconds: f32, controls: Controls) -> &mut Self {
        for _ in 0..(seconds / STEP).round() as u32 {
            let spec = Spec::new(
                &self.desc,
                self.desc.dynamics.as_ref().unwrap(),
                &self.tyres,
            );
            solve(
                &spec,
                &controls,
                &mut self.state,
                &mut self.body,
                GRAVITY,
                STEP,
                &self.ground,
            );
            if self.wears {
                let speed = self.body.velocity.length();
                wear(&spec, &mut self.state, 20.0, speed, STEP);
            }
        }
        self
    }

    fn rolling(mut self, speed: f32) -> Self {
        self.body.velocity.z = -speed;
        for (wheel, desc) in self.state.wheels.iter_mut().zip(&self.desc.wheels) {
            wheel.spin = speed / desc.radius;
        }
        self.run(0.5, Controls::default());
        self
    }

    fn speed(&self) -> f32 {
        self.body.velocity.dot(self.body.rotation * Vec3::NEG_Z)
    }

    /// Metres from `speed` to rest with the pedal down.
    fn stops(mut self, speed: f32) -> f32 {
        self = self.rolling(speed);
        let from = self.body.position;
        for _ in 0..1200 {
            self.run(STEP, BRAKES);
            if self.speed() < 0.1 {
                break;
            }
        }
        (self.body.position - from).length()
    }
}

const GOES: Controls = Controls {
    throttle: 1.0,
    brake: 0.0,
    steer: 0.0,
    handbrake: 0.0,
    clutch: 0.0,
    gear: None,
    helped: true,
};
const BRAKES: Controls = Controls {
    throttle: 0.0,
    brake: 1.0,
    ..GOES
};
const RESTS: Controls = Controls {
    throttle: 0.0,
    ..GOES
};

#[test]
fn it_stands_still_on_its_springs() {
    let mut car = car(|_| {});
    car.run(4.0, RESTS);
    let load: f32 = car.state.wheels.iter().map(|w| w.load).sum();
    assert!((load - MASS * 9.81).abs() < MASS * 0.05, "{load}");
    assert!(car.body.velocity.length() < 0.01, "{:?}", car.body.velocity);
    let pressed = car.desc.wheels[0].rest_length - car.state.wheels[0].length;
    assert!(
        (pressed - MASS * 9.81 / 4.0 / 35_000.0).abs() < 0.01,
        "{pressed}"
    );
}

#[test]
fn it_holds_on_a_hill_with_the_brake_on_and_rolls_down_without() {
    let hill = Vec3::new(0.0, 1.0, -0.15).normalize();
    let down = |brake: f32| {
        let mut car = car(|_| {});
        car.ground.normal = hill;
        car.body.rotation = Quat::from_rotation_arc(Vec3::Y, hill);
        let arm = car.body.centre - car.body.position;
        car.body.centre = car.body.position + car.body.rotation * arm;
        car.run(2.0, BRAKES);
        let from = car.body.position;
        car.run(3.0, Controls { brake, ..RESTS });
        (car.body.position - from).length()
    };
    assert!(down(1.0) < 0.02, "{}", down(1.0));
    assert!(down(0.0) > 2.0, "{}", down(0.0));
}

#[test]
fn it_goes_up_through_its_gears_and_stops() {
    let mut car = car(|_| {});
    car.run(1.0, RESTS).run(12.0, GOES);
    assert!(car.speed() > 28.0, "{}", car.speed());
    assert!(car.state.gear >= 3, "{}", car.state.gear);
    car.run(8.0, BRAKES);
    assert!(car.speed().abs() < 0.1, "{}", car.speed());
    // Backwards, as ever, by pulling the throttle back.
    car.run(
        3.0,
        Controls {
            throttle: -1.0,
            ..RESTS
        },
    );
    assert!(car.speed() < -3.0 && car.state.gear == -1);
}

#[test]
fn the_same_inputs_give_the_same_bits_and_more_steps_about_the_same() {
    let run = |substeps: u32| {
        let mut car = car(|d| d.substeps = substeps);
        car.run(5.0, GOES).run(
            2.0,
            Controls {
                steer: 0.3,
                throttle: 0.3,
                ..GOES
            },
        );
        car
    };
    let (a, b) = (run(8), run(8));
    assert_eq!(a.body, b.body);
    assert_eq!(a.state, b.state);
    let fine = run(16);
    let apart = (a.body.position - fine.body.position).length();
    assert!(apart < 1.5, "{apart}");
}

#[test]
fn it_turns_where_it_is_steered() {
    let mut car = car(|_| {}).rolling(15.0);
    car.run(
        2.0,
        Controls {
            steer: 0.2,
            throttle: 0.2,
            ..GOES
        },
    );
    // To the right.
    assert!(car.body.position.x > 3.0, "{:?}", car.body.position);
    // The steering pulls back to the left, and the outer wheels carry more.
    assert!(car.state.steer_force < -0.5, "{}", car.state.steer_force);
    assert!(car.state.wheels[0].load > car.state.wheels[1].load * 1.2);
}

#[test]
fn wet_ground_and_bad_ground_take_longer_to_stop_on() {
    let dry = car(|_| {}).stops(25.0);
    assert!((25.0..60.0).contains(&dry), "{dry}");
    let mut wet = car(|_| {});
    wet.ground.wetness = 1.0;
    let mut dirt = car(|_| {});
    dirt.ground.surface = SurfaceMaterial {
        grip: 0.55,
        roughness: 0.02,
        ..SurfaceMaterial::default()
    };
    let (wet, dirt) = (wet.stops(25.0), dirt.stops(25.0));
    assert!(wet > dry * 1.2, "{wet} {dry}");
    assert!(dirt > dry * 1.4, "{dirt} {dry}");
}

#[test]
fn antilock_keeps_the_wheels_turning() {
    let locked = |antilock: f32| {
        let mut car = car(|d| {
            d.aids.antilock = antilock;
            d.brakes.torque = 12_000.0;
        })
        .rolling(25.0);
        let mut still = 0;
        for _ in 0..60 {
            car.run(STEP, BRAKES);
            still += u32::from(car.state.wheels[0].spin.abs() < 1.0);
        }
        still
    };
    assert!(locked(0.0) > 20, "{}", locked(0.0));
    assert!(locked(1.0) < 5, "{}", locked(1.0));
}

#[test]
fn traction_control_keeps_them_from_spinning() {
    let spins = |traction: f32| {
        let mut car = car(|d| d.aids.traction = traction);
        car.desc.engine.torque_curve = vec![[0.0, 700.0]];
        car.run(1.0, RESTS);
        let mut most = 0.0f32;
        for _ in 0..120 {
            car.run(STEP, GOES);
            most = most.max(car.state.wheels[2].spin * 0.35 - car.speed());
        }
        most
    };
    assert!(
        spins(1.0) < spins(0.0) * 0.6,
        "{} {}",
        spins(1.0),
        spins(0.0)
    );
}

#[test]
fn stability_control_keeps_it_from_going_round() {
    let turned = |stability: f32| {
        let mut car = car(|d| {
            d.aids.stability = stability;
            // Loose at the back.
            d.axles = vec![
                AxleDesc {
                    wheels: vec![0, 1],
                    bar: 0.0,
                    ..AxleDesc::default()
                },
                AxleDesc {
                    wheels: vec![2, 3],
                    bar: 60_000.0,
                    ..AxleDesc::default()
                },
            ];
        });
        car.tyres = vec![TyreDesc::default(); 4];
        for tyre in &mut car.tyres[2..] {
            tyre.grip_across = 0.8;
        }
        let mut car = car.rolling(28.0);
        let mut most = 0.0f32;
        for _ in 0..90 {
            car.run(
                STEP,
                Controls {
                    steer: 0.35,
                    ..RESTS
                },
            );
            let right = car.body.rotation * Vec3::X;
            let slides = car.body.velocity.dot(right).atan2(car.speed().abs());
            most = most.max(slides.abs());
        }
        most
    };
    assert!(
        turned(1.0) < turned(0.0) * 0.8,
        "{} {}",
        turned(1.0),
        turned(0.0)
    );
}

#[test]
fn a_wing_presses_it_down_and_holds_it_back() {
    let wing = AeroDesc {
        drag: 0.6,
        surfaces: vec![AeroSurfaceDesc {
            name: "wing".into(),
            angle: 10.0,
            ..AeroSurfaceDesc::default()
        }],
        ..AeroDesc::default()
    };
    let mut car = car(|d| d.aero = wing).rolling(50.0);
    car.run(STEP, RESTS);
    let (drag, down) = (car.state.drag, car.state.down);
    assert!(down > 400.0 && drag > 700.0, "{down} {drag}");
    assert!(car.state.wheels[2].load > car.state.wheels[0].load + 80.0);
    car.state.wings = vec![0.0];
    car.run(STEP, RESTS);
    assert!(car.state.down < 1.0 && car.state.drag < drag);
}

#[test]
fn hard_driving_warms_and_wears_it() {
    let mut car = car(|_| {}).rolling(20.0);
    let round = Controls {
        steer: 0.25,
        throttle: 0.3,
        ..GOES
    };
    car.run(30.0, round);
    let outer = car.state.wheels[0].tyre;
    assert!(outer.tread > 30.0 && outer.tread < 250.0, "{outer:?}");
    assert!(outer.wear > 0.0 && outer.wear < 0.2, "{outer:?}");
    let warm = car.state.wheels[0].tyre.tread;
    car.run(60.0, BRAKES);
    assert!(car.state.wheels[0].tyre.tread < warm);
    let mut car = self::car(|_| {}).rolling(35.0);
    // Short of locking them: a wheel that stands still warms its tyre, not its brake.
    car.run(
        4.0,
        Controls {
            brake: 0.35,
            ..RESTS
        },
    );
    let brake = car.state.wheels[0].brake_heat;
    assert!(brake > 40.0 && brake < 600.0, "{brake}");
}

#[test]
fn a_manual_gearbox_wants_its_clutch() {
    let manual = |clutch: f32| {
        let mut car = car(|d| {
            d.drivetrain.gearbox = GearboxKind::Manual;
            d.damage = Some(DamageDesc::default());
        });
        car.state.engine = 500.0;
        car.run(
            STEP,
            Controls {
                gear: Some(1),
                clutch,
                throttle: 1.0,
                ..GOES
            },
        );
        car.state.gear
    };
    assert_eq!(manual(1.0), 1);
    assert_eq!(manual(0.0), 0);
    let mut paddles = car(|d| d.drivetrain.gearbox = GearboxKind::Sequential).rolling(15.0);
    let gear = |gear| Controls {
        gear: Some(gear),
        throttle: 0.5,
        ..GOES
    };
    paddles.run(0.5, gear(2));
    paddles.run(0.1, gear(3));
    assert!(paddles.state.shifting > 0.0);
    paddles.run(0.5, gear(3));
    assert_eq!(paddles.state.gear, 3);
}

#[test]
fn a_locked_axle_pulls_with_one_wheel_on_ice() {
    struct Half;
    impl Ground for Half {
        fn under(&self, wheel: usize, mount: Vec3, down: Vec3, reach: f32) -> Option<Under> {
            let mut under = Plane::default().under(wheel, mount, down, reach)?;
            under.surface.grip = if wheel.is_multiple_of(2) { 0.03 } else { 1.0 };
            Some(under)
        }
    }
    let speed = |kind| {
        let rear = AxleDesc {
            wheels: vec![2, 3],
            differential: DifferentialDesc {
                kind,
                ..DifferentialDesc::default()
            },
            ..AxleDesc::default()
        };
        let mut car = car(|d| d.axles = vec![rear]);
        let spec = Spec::new(&car.desc, car.desc.dynamics.as_ref().unwrap(), &[]);
        for _ in 0..75 {
            solve(
                &spec,
                &GOES,
                &mut car.state,
                &mut car.body,
                GRAVITY,
                STEP,
                &Half,
            );
        }
        car.body.velocity.length()
    };
    assert!(speed(DifferentialKind::Locked) > speed(DifferentialKind::Open) * 2.0);
}

#[test]
fn an_impact_harms_what_it_hit() {
    let mut car = car(|d| d.damage = Some(DamageDesc::default()));
    let spec = Spec::new(&car.desc, car.desc.dynamics.as_ref().unwrap(), &[]);
    let corner = Vec3::new(-0.8, 0.0, -1.6);
    assert_eq!(impact(&spec, &mut car.state, corner, 1.0), 0.0);
    let bad = impact(&spec, &mut car.state, corner, 12.0);
    assert!(bad > 0.3 && bad < 0.7, "{bad}");
    let state = &car.state;
    assert!(state.wheels[0].harm > 0.3 && state.wheels[3].harm == 0.0);
    assert!(state.aero_harm > state.engine_harm && state.engine_harm > 0.0);
    // Bent, it no longer runs straight.
    car.run(1.0, RESTS);
    let mut car = car.rolling(20.0);
    car.run(3.0, RESTS);
    assert!(car.body.position.x.abs() > 0.3, "{:?}", car.body.position);
}

fn ring() -> Line {
    let route: Vec<RoutePoint> = (0..72)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 72.0;
            RoutePoint {
                position: Vec3::new(90.0 * a.cos(), 0.0, 60.0 * a.sin()),
                left: 6.0,
                right: 6.0,
                bank: 0.0,
            }
        })
        .collect();
    let pace = Pace {
        grip: 0.8,
        ..Pace::default()
    };
    Line::along(&route, true, &pace).expect("a ring")
}

fn put(car: &mut Car, line: &Line, distance: f32) {
    let place = line.at(distance);
    let turn = Quat::from_rotation_arc(Vec3::NEG_Z, place.heading);
    let arm = car.body.centre - car.body.position;
    car.body.position = place.position + Vec3::Y * 0.72;
    car.body.rotation = turn;
    car.body.centre = car.body.position + turn * arm;
}

fn seen(car: &Car) -> Body {
    Body {
        position: car.body.position,
        forward: car.body.rotation * Vec3::NEG_Z,
        velocity: car.body.velocity,
        half_length: 2.0,
        half_width: 0.9,
    }
}

const STEERS: Steers = Steers {
    wheelbase: 2.4,
    furthest: 0.55,
};

#[test]
fn a_driver_goes_round_and_keeps_to_the_line() {
    let line = ring();
    let mut car = car(|_| {});
    put(&mut car, &line, 0.0);
    let mut progress = Progress::default();
    let mut off = 0.0f32;
    for _ in 0..60 * 75 {
        let me = seen(&car);
        let controls = drive(
            &line,
            &Driver::default(),
            &mut progress,
            &me,
            &STEERS,
            &[],
            STEP,
        );
        car.run(STEP, controls);
        off = off.max(progress.offset.abs());
    }
    assert!(progress.rounds >= 2, "{progress:?}");
    assert!(off < 2.5, "{off}");
}

#[test]
fn a_quicker_driver_passes_a_slower_one_without_touching() {
    let line = ring();
    let (mut slow, mut quick) = (car(|_| {}), car(|_| {}));
    put(&mut slow, &line, 40.0);
    put(&mut quick, &line, 10.0);
    let mut at = [Progress::default(), Progress::default()];
    let lazy = Driver {
        pace: 0.55,
        ..Driver::default()
    };
    let (mut nearest, mut led) = (f32::MAX, false);
    for _ in 0..60 * 60 {
        let (a, b) = (seen(&slow), seen(&quick));
        let first = drive(&line, &lazy, &mut at[0], &a, &STEERS, &[b], STEP);
        let second = drive(
            &line,
            &Driver::default(),
            &mut at[1],
            &b,
            &STEERS,
            &[a],
            STEP,
        );
        slow.run(STEP, first);
        quick.run(STEP, second);
        nearest = nearest.min((a.position - b.position).length());
        led |= line.apart(at[0].distance, at[1].distance) > 10.0;
    }
    assert!(led, "{at:?}");
    assert!(nearest > 1.8, "{nearest}");
}

/// What a second of it costs, for `docs/perf.md`.
#[test]
#[ignore = "a measurement"]
fn how_long_a_second_takes() {
    for substeps in [1, 8, 16] {
        let mut car = car(|d| d.substeps = substeps);
        let began = std::time::Instant::now();
        let turns = Controls {
            throttle: 0.5,
            steer: 0.1,
            ..GOES
        };
        car.run(100.0, turns);
        let each = began.elapsed().as_secs_f64() / 6_000.0;
        println!("{substeps} substeps: {:.2} us a step", each * 1e6);
    }
}
