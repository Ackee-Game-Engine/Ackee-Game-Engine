//! One step of the physics, in many small ones.

use ackee_core::math::{Mat3, Quat, Vec3};
use ackee_scene::vehicle_dynamics::{AidsDesc, DifferentialDesc, GearboxKind, SurfaceMaterial};

use crate::drive::{Crank, Output, RPM, turn};
use crate::tyre::{Condition, grip_left, push};
use crate::{Spec, curve};

/// What is asked of it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Controls {
    /// From -1 to 1. Below 0 it brakes, and then drives backwards, where no gear is asked for.
    pub throttle: f32,
    pub brake: f32,
    /// To the right.
    pub steer: f32,
    pub handbrake: f32,
    /// How far down the clutch is.
    pub clutch: f32,
    /// -1 is reverse and 0 neutral; the gearbox chooses without one.
    pub gear: Option<i32>,
    /// Whether the steering, the clutch, the gears and the aids are worked for whoever drives. Without it
    /// the vehicle has just what is asked.
    pub helped: bool,
}

/// The ground under a wheel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Under {
    pub point: Vec3,
    pub normal: Vec3,
    pub surface: SurfaceMaterial,
    pub wetness: f32,
}

/// Finds the ground under a wheel: which one, where it is mounted, which way is down and how far.
pub trait Ground {
    fn under(&self, wheel: usize, mount: Vec3, down: Vec3, reach: f32) -> Option<Under>;
}

/// The body the wheels are on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chassis {
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// Radians a second.
    pub spin: Vec3,
    /// Its centre of mass, in the world.
    pub centre: Vec3,
    pub mass: f32,
    /// In the world, as it is turned now.
    pub inverse_inertia: Mat3,
}

impl Chassis {
    fn velocity_at(&self, point: Vec3) -> Vec3 {
        self.velocity + self.spin.cross(point - self.centre)
    }
}

/// A wheel as the last step left it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelState {
    /// Radians a second, rolling forwards, and how far it has turned.
    pub spin: f32,
    pub turned: f32,
    /// Metres from where it is mounted to its middle, and how fast that grows.
    pub length: f32,
    pub length_speed: f32,
    /// How much faster than the ground it turns, as a share, and the tangent of the angle it
    /// slides at, to the left.
    pub slip: f32,
    pub drift: f32,
    /// Radians it points to the right, and leans to the right against the ground.
    pub steer: f32,
    pub lean: f32,
    /// Newtons on it, and that the ground pushes it with the way it points and to its right.
    pub load: f32,
    pub along: f32,
    pub across: f32,
    /// How far along its curve it is: it holds the most at about 2.
    pub slide: f32,
    /// The share of its grip it has.
    pub grip: f32,
    pub under: Option<Under>,
    pub tyre: Condition,
    /// Degrees Celsius.
    pub brake_heat: f32,
    /// The share of the brake that antilock lets through.
    pub antilock: f32,
    /// How badly it is bent, 0 to 1.
    pub harm: f32,
    /// Joules of sliding, of rolling and of braking since they were last worn off.
    pub slid: f32,
    pub rolled: f32,
    pub braked: f32,
}

impl WheelState {
    pub fn new(tyre: Condition) -> Self {
        Self {
            spin: 0.0,
            turned: 0.0,
            length: 0.0,
            length_speed: 0.0,
            slip: 0.0,
            drift: 0.0,
            steer: 0.0,
            lean: 0.0,
            load: 0.0,
            along: 0.0,
            across: 0.0,
            slide: 0.0,
            grip: 1.0,
            under: None,
            tyre,
            brake_heat: tyre.tread,
            antilock: 1.0,
            harm: 0.0,
            slid: 0.0,
            rolled: 0.0,
            braked: 0.0,
        }
    }
}

/// A vehicle as the last step left it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub wheels: Vec<WheelState>,
    /// Radians a second.
    pub engine: f32,
    pub gear: i32,
    /// The gear it is going into, and the seconds until it is there.
    pub next_gear: i32,
    pub shifting: f32,
    /// Seconds since it last changed gear.
    pub settled: f32,
    /// How much of it the clutch holds, and the newton-metres it carries.
    pub clutch: f32,
    pub carried: f32,
    /// The share of the throttle that traction control lets through, and that the engine has.
    pub traction: f32,
    pub throttle: f32,
    /// Radians the steered wheels point to the right.
    pub steer: f32,
    /// Newton-metres at the steering wheel, turning it to the right.
    pub steer_force: f32,
    /// The angles of its wings, degrees, once one was set.
    pub wings: Vec<f32>,
    /// Newtons the air pushes it back and down with.
    pub drag: f32,
    pub down: f32,
    /// How badly each is harmed, 0 to 1.
    pub aero_harm: f32,
    pub engine_harm: f32,
    pub gearbox_harm: f32,
    /// Gears that ground since they were last worn off.
    pub ground: u32,
}

impl State {
    /// One as it stands new, in air of so many degrees.
    pub fn new(spec: &Spec<'_>, air: f32) -> Self {
        let mut state = Self {
            engine: spec.desc.engine.idle_rpm / RPM,
            clutch: 1.0,
            traction: 1.0,
            settled: 10.0,
            ..Self::default()
        };
        state.fit(spec, air);
        state
    }

    /// Gives every wheel a state.
    pub fn fit(&mut self, spec: &Spec<'_>, air: f32) {
        self.wheels.truncate(spec.desc.wheels.len());
        for i in self.wheels.len()..spec.desc.wheels.len() {
            let mut tyre = Condition::new(&spec.tyre(i), air);
            let pressure = spec.axles[spec.axle_of[i]].pressure;
            if pressure > 0.0 {
                tyre.pressure = pressure;
            }
            self.wheels.push(WheelState {
                length: spec.desc.wheels[i].rest_length,
                ..WheelState::new(tyre)
            });
        }
    }
}

/// Slips are taken against at least this speed, metres a second.
const SLOW: f32 = 0.6;
/// The ground is looked for again after this many seconds of small steps.
const LOOK: f32 = 0.004;
/// The air, kilograms a cubic metre.
const AIR: f32 = 1.225;

/// Takes a vehicle through `dt` seconds.
pub fn solve(
    spec: &Spec<'_>,
    controls: &Controls,
    state: &mut State,
    chassis: &mut Chassis,
    gravity: Vec3,
    dt: f32,
    ground: &impl Ground,
) {
    if spec.desc.wheels.is_empty() || dt <= 0.0 || chassis.mass <= 0.0 {
        return;
    }
    let most = (ackee_scene::vehicle_dynamics::MAX_RATE * dt + 0.01).floor() as u32;
    let steps = spec.dynamics.substeps.clamp(1, most.max(1));
    let h = dt / steps as f32;
    let look = ((LOOK / h).round() as u32).max(1);
    let forward = |c: &Chassis| c.velocity.dot(c.rotation * Vec3::NEG_Z);
    let asked = pedals(spec, controls, state, forward(chassis), dt);
    let mut force = 0.0;
    for step in 0..steps {
        if step % look == 0 {
            find_ground(spec, state, chassis, ground);
        }
        force += small_step(spec, controls, &asked, state, chassis, gravity, h);
    }
    state.steer_force = force / steps as f32;
}

/// What the pedals come to once the gearbox has had its say.
#[derive(Debug, Clone, Copy, Default)]
struct Pedals {
    throttle: f32,
    brake: f32,
    /// Revolutions a minute the engine is brought to while it is between gears.
    matched: Option<f32>,
}

/// Below this speed, metres a second, it can go from driving one way to the other.
const CREEP: f32 = 1.0;

/// Chooses the gear and what the throttle means in it.
fn pedals(spec: &Spec<'_>, controls: &Controls, state: &mut State, speed: f32, dt: f32) -> Pedals {
    let drivetrain = &spec.dynamics.drivetrain;
    let throttle = controls.throttle.clamp(-1.0, 1.0);
    let mut out = Pedals {
        throttle: throttle.max(0.0),
        brake: controls.brake.clamp(0.0, 1.0),
        matched: None,
    };
    state.settled += dt;
    let top = spec.top_gear();
    let chooses = controls.helped
        && (controls.gear.is_none()
            || (drivetrain.gearbox == GearboxKind::Automatic && controls.gear > Some(0)));
    let mut wanted = match controls.gear {
        Some(gear) if !chooses => gear.clamp(-1, top),
        _ => state.gear,
    };
    let shaft = shaft_speed(spec, state);
    let rpm_in = |gear: i32| shaft * spec.ratio(gear) * RPM;
    if chooses {
        if throttle > 0.0 && state.gear <= 0 {
            match speed > -CREEP {
                true => wanted = 1,
                false => {
                    out.brake = out.brake.max(throttle);
                    out.throttle = 0.0;
                }
            }
        } else if throttle < 0.0 && controls.gear.is_none() {
            match state.gear >= 1 && speed > CREEP {
                true => out.brake = out.brake.max(-throttle),
                false => {
                    wanted = -1;
                    out.throttle = -throttle;
                }
            }
        } else if state.gear <= 0 && controls.gear > Some(0) {
            wanted = 1;
        }
        // Up and down, not so soon after the last that it hunts.
        if wanted >= 1 && state.gear >= 1 && state.shifting <= 0.0 && state.settled > 0.4 {
            let rpm = rpm_in(state.gear);
            let down = rpm_in(state.gear - 1);
            let kicked = out.throttle > 0.9 && down < spec.desc.shift_up_rpm * 0.85;
            if rpm > spec.desc.shift_up_rpm && state.gear < top {
                wanted = state.gear + 1;
            } else if state.gear > 1 && (rpm < spec.desc.shift_down_rpm || kicked) {
                wanted = state.gear - 1;
            }
        }
    }
    if state.shifting > 0.0 {
        state.shifting -= dt;
        if state.shifting <= 0.0 {
            state.shifting = 0.0;
            state.gear = state.next_gear;
            state.settled = 0.0;
        } else {
            out.matched = Some(rpm_in(state.next_gear));
        }
    } else if wanted != state.gear {
        let own_clutch =
            drivetrain.gearbox == GearboxKind::Manual && controls.gear.is_some() && controls.helped;
        let rpm = state.engine * RPM;
        let close = (rpm_in(wanted) - rpm).abs() < 250.0;
        if own_clutch && wanted != 0 && controls.clutch < 0.5 && !close {
            // It grinds, and stays out of gear until the clutch is down.
            if state.gear != 0 {
                state.ground += 1;
            }
            state.gear = 0;
        } else {
            let late = 1.0 + 3.0 * state.gearbox_harm;
            let between = state.gear != 0 && wanted != 0 && !own_clutch && controls.helped;
            state.next_gear = wanted;
            state.shifting = if between {
                drivetrain.shift_time * late
            } else {
                0.0
            };
            if state.shifting <= 0.0 {
                state.gear = wanted;
                state.settled = 0.0;
            } else {
                out.matched = Some(rpm_in(wanted));
            }
        }
    }
    out
}

/// The driven wheels, the axle each is on among the driven ones, and the share each takes.
fn outputs(spec: &Spec<'_>) -> (Vec<(usize, Output)>, Vec<DifferentialDesc>) {
    let mut wheels = Vec::new();
    let mut differentials = Vec::new();
    for axle in &spec.axles {
        let on: Vec<usize> = (axle.wheels.iter())
            .map(|&w| w as usize)
            .filter(|&w| spec.desc.wheels[w].driven)
            .collect();
        if on.is_empty() {
            continue;
        }
        for &w in &on {
            let output = Output {
                axle: differentials.len(),
                share: axle.drive_share.max(0.0) / on.len() as f32,
                inertia: axle.spin_inertia.max(0.01),
                ..Output::default()
            };
            wheels.push((w, output));
        }
        differentials.push(axle.differential);
    }
    let all: f32 = wheels.iter().map(|(_, o)| o.share).sum();
    let count = wheels.len().max(1) as f32;
    for (_, output) in &mut wheels {
        output.share = match all > 0.0 {
            true => output.share / all,
            false => 1.0 / count,
        };
    }
    (wheels, differentials)
}

/// How fast the wheels turn what drives them, radians a second before any gear.
fn shaft_speed(spec: &Spec<'_>, state: &State) -> f32 {
    let (wheels, _) = outputs(spec);
    (wheels.iter())
        .map(|(w, o)| o.share * state.wheels[*w].spin)
        .sum()
}

fn find_ground(spec: &Spec<'_>, state: &mut State, chassis: &Chassis, ground: &impl Ground) {
    let down = chassis.rotation * Vec3::NEG_Y;
    for (i, wheel) in spec.desc.wheels.iter().enumerate() {
        let mount = chassis.position + chassis.rotation * Vec3::from_array(wheel.position);
        let reach = wheel.rest_length + wheel.travel + 0.1;
        state.wheels[i].under = ground.under(i, mount, down, reach).map(|mut under| {
            under.point += under.normal * bump(&under);
            under
        });
    }
}

/// How high a rough ground stands at a point. Its waves repeat over every whole kilometre that a
/// world's origin moves by.
fn bump(under: &Under) -> f32 {
    let rough = under.surface.roughness;
    if rough <= 0.0 {
        return 0.0;
    }
    let whole = (1024.0 / under.surface.bump_length.clamp(0.1, 64.0)).round();
    let wave = |v: f32, times: f32| libm::sinf(v * std::f32::consts::TAU * whole * times / 1024.0);
    let (x, z) = (under.point.x, under.point.z);
    rough * 0.5 * (wave(x, 1.0) * wave(z, 1.0) + 0.5 * wave(x, 3.0) + 0.5 * wave(z, 2.0))
}

/// One small step. Answers the newton-metres at the steering wheel.
fn small_step(
    spec: &Spec<'_>,
    controls: &Controls,
    asked: &Pedals,
    state: &mut State,
    chassis: &mut Chassis,
    gravity: Vec3,
    h: f32,
) -> f32 {
    let dynamics = spec.dynamics;
    let desc = spec.desc;
    let up = chassis.rotation * Vec3::Y;
    let down = -up;
    let forward = chassis.rotation * Vec3::NEG_Z;
    let right = chassis.rotation * Vec3::X;
    let speed = chassis.velocity.dot(forward);
    let helped = controls.helped;
    let aids = match helped {
        true => dynamics.aids,
        false => AidsDesc {
            traction: 0.0,
            antilock: 0.0,
            stability: 0.0,
            ..dynamics.aids
        },
    };

    // The steering goes to where it is asked to be.
    let furthest = desc.max_steer_degrees.to_radians();
    let target = controls.steer.clamp(-1.0, 1.0) * furthest;
    let reach = match helped {
        true => desc.steer_speed.to_radians() * h,
        false => f32::INFINITY,
    };
    state.steer += (target - state.steer).clamp(-reach, reach);
    point_wheels(spec, state);

    let mut force = Vec3::ZERO;
    let mut torque = Vec3::ZERO;
    let centre = chassis.centre;
    let mut push_at = |f: Vec3, at: Vec3| {
        force += f;
        torque += (at - centre).cross(f);
    };

    // The springs, axle by axle, and what each tyre has on it.
    let mut pressed = [0.0f32; 2];
    for axle in &spec.axles {
        for (side, &w) in axle.wheels.iter().enumerate() {
            pressed[side] = desc.wheels[w as usize].rest_length - state.wheels[w as usize].length;
        }
        for (side, &w) in axle.wheels.iter().enumerate() {
            let w = w as usize;
            let bar = match axle.wheels.len() {
                2 => axle.bar * (pressed[side] - pressed[1 - side]),
                _ => 0.0,
            };
            let mount =
                chassis.position + chassis.rotation * Vec3::from_array(desc.wheels[w].position);
            let tyre = spec.tyre(w);
            let wheel = &mut state.wheels[w];
            let sound = 1.0 - 0.5 * wheel.harm;
            let (spring, damper) = (
                axle.spring * sound,
                sound
                    * match wheel.length_speed < 0.0 {
                        true => axle.bump,
                        false => axle.rebound,
                    },
            );
            let limits = (
                (desc.wheels[w].rest_length - desc.wheels[w].travel).max(0.0),
                desc.wheels[w].rest_length + desc.wheels[w].travel,
            );
            // Pushing the wheel down and the chassis up, but for what the small step changes.
            let stop = (limits.0 - wheel.length).max(0.0);
            let stop_rate = if stop > 0.0 { axle.bump_stop } else { 0.0 };
            let held = spring * (desc.wheels[w].rest_length + axle.ride_height - wheel.length)
                + stop_rate * stop
                + bar;
            let hub = mount + down * wheel.length;
            let (mut load, mut rate, mut damping) = (0.0, 0.0, 0.0);
            if let Some(under) = &wheel.under {
                let squeezed = desc.wheels[w].radius - (hub - under.point).dot(under.normal);
                if squeezed > 0.0 {
                    let moving = chassis.velocity_at(hub) + down * wheel.length_speed;
                    let facing = -down.dot(under.normal);
                    load =
                        (tyre.rate * squeezed - tyre.damping * moving.dot(under.normal)).max(0.0);
                    (rate, damping) = (tyre.rate * facing, tyre.damping * facing);
                    load *= facing.max(0.0);
                }
            }
            // The hub between the two springs, both taken at the end of the small step.
            let mass = axle.hub_mass.max(1.0);
            let stiff = spring + stop_rate + rate;
            let slows = 1.0 + h * (damper + damping) / mass + h * h * stiff / mass;
            let before = wheel.length;
            wheel.length_speed = (wheel.length_speed + h * (held - load) / mass) / slows;
            wheel.length += wheel.length_speed * h;
            if wheel.length > limits.1 {
                wheel.length = limits.1;
                wheel.length_speed = wheel.length_speed.min(0.0);
            }
            let least = limits.0 - 0.1;
            if wheel.length < least {
                wheel.length = least;
                wheel.length_speed = wheel.length_speed.max(0.0);
            }
            let lifts =
                held - (spring + stop_rate) * (wheel.length - before) - damper * wheel.length_speed;
            push_at(up * lifts, mount);
            wheel.load = load;
        }
    }

    // The tyres.
    let mut steering = 0.0;
    let mut twist = Vec3::ZERO;
    for w in 0..desc.wheels.len() {
        let radius = desc.wheels[w].radius.max(0.05);
        let tyre = spec.tyre(w);
        let mount = chassis.position + chassis.rotation * Vec3::from_array(desc.wheels[w].position);
        let wheel = &mut state.wheels[w];
        let Some(under) = wheel.under.filter(|_| wheel.load > 0.0) else {
            wheel.load = 0.0;
            (wheel.along, wheel.across, wheel.slide) = (0.0, 0.0, 0.0);
            (wheel.slip, wheel.drift) = (0.0, 0.0);
            continue;
        };
        let hub = mount + down * wheel.length;
        let at = hub - under.normal * (hub - under.point).dot(under.normal);
        let points = forward * libm::cosf(wheel.steer) + right * libm::sinf(wheel.steer);
        let along = (points - under.normal * points.dot(under.normal)).normalize_or_zero();
        let across = along.cross(under.normal);
        let moving = chassis.velocity_at(at);
        let (rolls, slides) = (moving.dot(along), moving.dot(across));
        let turns = wheel.spin * radius;
        // A slip builds up over the metres it rolls, and holds like a spring where it stands.
        let eased = h * rolls.abs() / tyre.relaxation;
        let settle = |now: f32, apart: f32, least: f32| {
            let next = (now + h * apart / tyre.relaxation) / (1.0 + eased);
            let most = (apart / rolls.abs().max(SLOW)).abs().max(least);
            next.clamp(-most, most)
        };
        wheel.slip = settle(wheel.slip, turns - rolls, 0.15);
        wheel.drift = settle(wheel.drift, -slides, 0.2);
        wheel.grip = grip_left(&tyre, &wheel.tyre, &under.surface, under.wetness);
        let leans = libm::asinf(up.dot(across).clamp(-1.0, 1.0)) + wheel.lean;
        let push = push(
            &tyre,
            wheel.load,
            wheel.slip,
            wheel.drift,
            leans,
            wheel.grip,
        );
        // Near rest the springs of the tyre would ring.
        let still = (1.0 - rolls.abs() / (3.0 * SLOW)).max(0.0);
        let calm = 0.05 * wheel.load * still;
        let held = crate::tyre::most(&tyre, wheel.load, wheel.grip);
        wheel.along = (push.along + calm * (turns - rolls)).clamp(-held.0, held.0);
        wheel.across = (push.across - calm * slides).clamp(-held.1, held.1);
        wheel.slide = push.slide;
        wheel.slid += h * ((wheel.along * (turns - rolls)).abs() + (wheel.across * slides).abs());
        push_at(along * wheel.along + across * wheel.across, at);
        twist += under.normal * push.turning;
        if desc.wheels[w].steered {
            // What turns the wheels straight turns the steering wheel back.
            steering -=
                (push.turning + wheel.across * dynamics.steering.trail) / dynamics.steering.ratio;
        }
    }

    turn_wheels(spec, controls, asked, &aids, state, speed, yaw(chassis), h);
    air(spec, state, chassis, &mut push_at);

    chassis.velocity += (force / chassis.mass + gravity) * h;
    chassis.spin += chassis.inverse_inertia * (torque + twist) * h;
    let arm = chassis.position - chassis.centre;
    let turned = turn_by(chassis.spin * h);
    chassis.centre += chassis.velocity * h;
    chassis.position = chassis.centre + turned * arm;
    chassis.rotation = (turned * chassis.rotation).normalize();
    steering
}

/// The turn about an axis by its length, radians.
fn turn_by(about: Vec3) -> Quat {
    let angle = about.length();
    if angle < 1e-9 {
        return Quat::IDENTITY;
    }
    let axis = about * (libm::sinf(0.5 * angle) / angle);
    Quat::from_xyzw(axis.x, axis.y, axis.z, libm::cosf(0.5 * angle))
}

/// How fast it turns to the right, radians a second.
fn yaw(chassis: &Chassis) -> f32 {
    -chassis.spin.dot(chassis.rotation * Vec3::Y)
}

/// Where each wheel points and how far it leans.
fn point_wheels(spec: &Spec<'_>, state: &mut State) {
    let base = spec.wheelbase();
    for axle in &spec.axles {
        for (side, &w) in axle.wheels.iter().enumerate() {
            let w = w as usize;
            let outwards = match (axle.wheels.len(), side) {
                (2, 0) => -1.0,
                (2, _) => 1.0,
                _ => 0.0,
            };
            let desc = &spec.desc.wheels[w];
            let wheel = &mut state.wheels[w];
            let mut steer = 0.0;
            if desc.steered {
                steer = state.steer;
                // Both wheels about one point, on a line through the rear axle.
                if base > 0.1 && steer.abs() > 1e-4 {
                    let radius = base / libm::tanf(steer) - desc.position[0];
                    let own = libm::atanf(base / radius);
                    steer += (own - steer) * spec.dynamics.steering.ackermann;
                }
            }
            let bent = 4.0 * wheel.harm;
            steer -= outwards * (axle.toe - bent).to_radians();
            wheel.steer = steer;
            let pressed = desc.rest_length - wheel.length;
            let camber = axle.camber + axle.camber_gain * pressed - 5.0 * wheel.harm;
            wheel.lean = outwards * camber.to_radians();
        }
    }
}

/// The engine, the clutch, the gears, the aids and the brakes turn the wheels.
#[expect(
    clippy::too_many_arguments,
    reason = "one call, and what it reads is all here"
)]
fn turn_wheels(
    spec: &Spec<'_>,
    controls: &Controls,
    asked: &Pedals,
    aids: &AidsDesc,
    state: &mut State,
    speed: f32,
    yaw: f32,
    h: f32,
) {
    let drivetrain = &spec.dynamics.drivetrain;
    let engine = &spec.desc.engine;
    let (mut wheels, differentials) = outputs(spec);
    for (w, output) in &mut wheels {
        let wheel = &state.wheels[*w];
        output.spin = wheel.spin;
        output.ground = -wheel.along * spec.desc.wheels[*w].radius.max(0.05);
    }

    // Traction control.
    let spins = (wheels.iter())
        .filter(|(w, _)| state.wheels[*w].load > 0.0)
        .map(|(w, _)| {
            let turns = state.wheels[*w].spin * spec.desc.wheels[*w].radius;
            (turns.abs() - speed.abs()) / speed.abs().max(3.0)
        })
        .fold(0.0f32, f32::max);
    let over = (spins / aids.traction_slip.max(0.01) - 1.0).clamp(-1.0, 1.0);
    state.traction = (state.traction - over * h * 12.0).clamp(1.0 - aids.traction, 1.0);

    // The engine.
    let rpm = state.engine * RPM;
    let rubs = drivetrain.friction + drivetrain.friction_by_speed * rpm / 1000.0;
    let mut throttle = asked.throttle * state.traction;
    if rpm > engine.max_rpm {
        throttle = 0.0;
    }
    if rpm < engine.idle_rpm {
        throttle = throttle.max(((engine.idle_rpm - rpm) / 150.0).min(0.5));
    }
    let whole = crate::curve(&engine.torque_curve, rpm) * (1.0 - 0.8 * state.engine_harm);
    let whole = if engine.torque_curve.is_empty() {
        0.0
    } else {
        whole
    };
    let mut torque = throttle * (whole + rubs) - rubs;
    let ratio = match state.shifting > 0.0 {
        true => 0.0,
        false => spec.ratio(state.gear),
    };
    if let Some(wanted) = asked.matched {
        let apart = wanted.clamp(engine.idle_rpm, engine.max_rpm) / RPM - state.engine;
        let most = whole.max(rubs) + rubs;
        torque = (apart * drivetrain.engine_inertia / (4.0 * h)).clamp(-most, most);
    }
    state.throttle = throttle;
    let shaft: f32 = wheels.iter().map(|(_, o)| o.share * o.spin).sum();
    state.clutch = if controls.helped
        && !(drivetrain.gearbox == GearboxKind::Manual && controls.gear.is_some())
    {
        // Let in as the engine comes up, and held once the wheels can turn it.
        let turned = shaft * ratio * RPM;
        let comes = (rpm / engine.idle_rpm.max(1.0) - 1.0) / 0.9;
        match turned > engine.idle_rpm * 1.05 {
            true => 1.0,
            false if asked.throttle > 0.0 => comes.clamp(0.0, 1.0),
            false => 0.0,
        }
    } else {
        1.0 - controls.clutch.clamp(0.0, 1.0)
    };
    let mut crank = Crank {
        speed: state.engine,
        inertia: drivetrain.engine_inertia.max(0.005),
        torque,
        holds: drivetrain.clutch * state.clutch,
        ratio,
        efficiency: drivetrain.efficiency,
    };
    let mut driven: Vec<Output> = wheels.iter().map(|(_, o)| *o).collect();
    state.carried = turn(
        &mut crank,
        &mut driven,
        &differentials,
        &drivetrain.centre,
        h,
    );
    state.engine = crank.speed;

    // What the vehicle should turn at, steered as it is, and how far off that it is.
    let helps = stability(spec, aids, state, speed, yaw);

    let mut turning = vec![0.0; state.wheels.len()];
    for ((w, _), o) in wheels.iter().zip(&driven) {
        turning[*w] = o.torque;
    }
    let brakes = &spec.dynamics.brakes;
    let pedal = asked.brake;
    let behind = (spec.axles.len().max(2) - 1) as f32;
    for (i, axle) in spec.axles.iter().enumerate() {
        let share = match (spec.axles.len(), i) {
            (1, _) => 1.0,
            (_, 0) => brakes.bias,
            _ => (1.0 - brakes.bias) / behind,
        };
        let inertia = axle.spin_inertia.max(0.01);
        for &w in &axle.wheels {
            let w = w as usize;
            let desc = &spec.desc.wheels[w];
            let radius = desc.radius.max(0.05);
            let wheel = &mut state.wheels[w];
            // Antilock.
            let turns = wheel.spin * radius;
            let locks = (speed.abs() - turns.abs()) / speed.abs().max(1.0);
            let locks = (locks / aids.brake_slip.max(0.01) - 1.0).clamp(-1.0, 1.0);
            wheel.antilock = match speed.abs() > 1.5 {
                true => (wheel.antilock - locks * h * 25.0).clamp(1.0 - aids.antilock, 1.0),
                false => 1.0,
            };
            let bite = curve(&brakes.fade, wheel.brake_heat);
            let whole = brakes.torque * share / axle.wheels.len() as f32;
            let mut stops = (whole * pedal * wheel.antilock + helps[w] * whole) * bite;
            if desc.handbrake {
                stops += brakes.handbrake * controls.handbrake.clamp(0.0, 1.0) * bite;
            }
            let free = wheel.spin + h * (turning[w] - wheel.along * radius) / inertia;
            let tyre = spec.tyre(w);
            let (rough, soft) = wheel.under.map_or((1.0, 1.0), |u| {
                let now = wheel.tyre.pressure_now().max(20.0);
                (u.surface.rolling, tyre.pressure / now)
            });
            let rolls = tyre.rolling * rough * soft * wheel.load * radius;
            // Neither turns it the other way.
            let slows = h * (stops + rolls) / inertia;
            let before = wheel.spin;
            wheel.spin = match free.abs() > slows {
                true => free - slows * free.signum(),
                false => 0.0,
            };
            let mean = 0.5 * (before + wheel.spin).abs();
            wheel.braked += stops.min(slows * inertia / h) * mean * h;
            wheel.rolled += rolls * mean * h;
            wheel.turned += wheel.spin * h;
        }
    }
}

/// The share of its brake each wheel is given to keep the vehicle turning as it is steered.
fn stability(spec: &Spec<'_>, aids: &AidsDesc, state: &State, speed: f32, yaw: f32) -> Vec<f32> {
    let mut out = vec![0.0; state.wheels.len()];
    let base = spec.wheelbase();
    if aids.stability <= 0.0 || speed < 5.0 || base < 0.1 {
        return out;
    }
    // A vehicle turns less than it is steered as it goes faster, and never more than it can hold.
    let wanted = speed * libm::tanf(state.steer) / (base + 0.0035 * speed * speed);
    let most = 0.9 * 9.81 / speed;
    let wanted = wanted.clamp(-most, most);
    let over = yaw - wanted;
    let off = ((over.abs() - 0.06) * 4.0).clamp(0.0, 1.0) * aids.stability;
    if off <= 0.0 {
        return out;
    }
    // Turning more to the right than it should, the left wheel in front holds it; turning less,
    // the right one behind pulls it round.
    let turns_more = over * yaw > 0.0 && yaw.abs() > wanted.abs();
    let (axle, outer) = match turns_more {
        true => (0, yaw > 0.0),
        false => (spec.axles.len() - 1, wanted <= 0.0),
    };
    let on = &spec.axles[axle].wheels;
    if on.len() == 2 {
        out[on[usize::from(!outer)] as usize] = off;
    }
    out
}

/// What the air pushes it with.
fn air(
    spec: &Spec<'_>,
    state: &mut State,
    chassis: &Chassis,
    push_at: &mut impl FnMut(Vec3, Vec3),
) {
    let aero = &spec.dynamics.aero;
    let fast = chassis.velocity.length();
    (state.drag, state.down) = (0.0, 0.0);
    if fast < 1.0 || spec.axles.is_empty() {
        return;
    }
    let q = 0.5 * AIR * fast * fast;
    let wind = chassis.velocity / fast;
    let (up, right, forward) = (
        chassis.rotation * Vec3::Y,
        chassis.rotation * Vec3::X,
        chassis.rotation * Vec3::NEG_Z,
    );
    let sideways = wind.dot(right);
    let yaw = libm::asinf(sideways.abs().min(1.0)).to_degrees();
    let height = |axle: usize| {
        let on = &spec.axles[axle].wheels;
        let sum: f32 = (on.iter())
            .map(|&w| {
                let desc = &spec.desc.wheels[w as usize];
                state.wheels[w as usize].length + desc.radius - desc.position[1]
            })
            .sum();
        sum / on.len() as f32
    };
    let last = spec.axles.len() - 1;
    let (front, rear) = (height(0), height(last));
    let base = spec.wheelbase();
    let pitch = match base > 0.1 {
        true => libm::atanf((rear - front) / base).to_degrees(),
        false => 0.0,
    };
    let left = (1.0 - state.aero_harm) * curve(&aero.by_pitch, pitch) * curve(&aero.by_yaw, yaw);
    let mut drag = aero.drag * (1.0 + 0.6 * state.aero_harm);
    let mut down = [
        aero.down_front * curve(&aero.by_height, front),
        aero.down_rear * curve(&aero.by_height, rear),
    ];
    for (i, wing) in aero.surfaces.iter().enumerate() {
        let angle = state.wings.get(i).copied().unwrap_or(wing.angle);
        let angle = angle.clamp(wing.least.min(wing.most), wing.most.max(wing.least));
        down[0] += wing.down * angle * wing.front;
        down[1] += wing.down * angle * (1.0 - wing.front);
        drag += wing.drag * angle.abs();
    }
    // Only the air that comes from in front.
    let ahead = wind.dot(forward).max(0.0);
    for (share, axle) in down.iter().zip([0, last]) {
        let newtons = q * share * left * ahead * ahead;
        let at = chassis.position + chassis.rotation * spec.axle_middle(axle);
        push_at(-up * newtons, at);
        state.down += newtons;
    }
    state.drag = q * drag;
    push_at(-wind * state.drag, chassis.centre);
    push_at(-right * (q * aero.side * sideways), chassis.centre);
}
