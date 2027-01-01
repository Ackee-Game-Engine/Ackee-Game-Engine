//! A combustion engine from what it is made of.
//!
//! How much air a cylinder takes in says what it can burn, and how far that is squeezed how much of
//! it turns the crank; what is asked too much of the fuel knocks. The formulas are the ones of any
//! textbook on engines, with one share of losses for what they leave out, so that an ordinary engine
//! comes out as strong as an ordinary engine is. One that is none, such as an electric motor, has an
//! `engine.torque` curve, which is taken as it is.

use std::collections::BTreeMap;

use ackee_vehicle::curve;

const AIR: f32 = 101_325.0;
/// Joules in a kilogram of air's worth of fuel, and kilograms of air to one of fuel.
const ENERGY: f32 = 2.99e6;
const TO_FUEL: f32 = 14.7;
const FOUR_PI: f32 = 4.0 * std::f32::consts::PI;
/// Where its heat is kept at while it can be.
const THERMOSTAT: f32 = 85.0;

/// An engine's numbers, without `engine.` before them, and what each is where no part says.
const NUMBERS: [(&str, f32); 21] = [
    ("cylinders", 4.0),
    ("bore", 0.086),
    ("stroke", 0.086),
    ("compression", 10.0),
    ("boost", 0.0),
    ("boost_rpm", 3000.0),
    ("charge_cooling", 0.0),
    ("restriction", 0.0),
    ("octane", 95.0),
    ("idle", 900.0),
    ("limit", 6500.0),
    ("friction", 1.0),
    ("efficiency", 1.0),
    ("output", 1.0),
    ("heat_capacity", 60_000.0),
    ("cooling", 600.0),
    ("cooling_by_speed", 20.0),
    ("max_heat", 115.0),
    ("inertia", 0.0),
    ("strokes", 4.0),
    ("air_temperature", 20.0),
];

const CURVES: [&str; 5] = ["airflow", "mixture", "ignition", "boost_shape", "torque"];

/// What one of an engine's numbers is where no part says.
pub(crate) fn base(name: &str) -> Option<f32> {
    let own = name.strip_prefix("engine.")?;
    NUMBERS.iter().find(|(n, _)| *n == own).map(|(_, v)| *v)
}

pub(crate) fn is_curve(name: &str) -> bool {
    (name.strip_prefix("engine.")).is_some_and(|own| CURVES.contains(&own))
}

/// An engine.
#[derive(Debug, Clone, PartialEq)]
pub struct Engine {
    /// How many, and metres.
    pub cylinders: f32,
    pub bore: f32,
    pub stroke: f32,
    pub compression: f32,
    /// What it is blown with over the air about it, in bar, and the revolutions it is there from.
    pub boost: f32,
    pub boost_rpm: f32,
    /// The share of the heat of being blown that is taken out again.
    pub charge_cooling: f32,
    /// The share of the air its intake and exhaust keep from it.
    pub restriction: f32,
    pub octane: f32,
    pub idle: f32,
    pub limit: f32,
    /// Times an ordinary engine's.
    pub friction: f32,
    pub efficiency: f32,
    /// Times everything it gives: 0 is an engine that gives none.
    pub output: f32,
    /// Joules a degree, and watts a degree at rest and for each metre a second.
    pub heat_capacity: f32,
    pub cooling: f32,
    pub cooling_by_speed: f32,
    /// Degrees it may have.
    pub max_heat: f32,
    /// 4, or 2 for one that fires every turn.
    pub strokes: f32,
    /// Degrees of the air about it that its curve is worked out for.
    pub air: f32,
    /// By revolutions a minute: the share of its cylinders it fills, air to fuel against what burns
    /// all of both, degrees the spark is before its best place, and the share of its boost.
    airflow: Vec<[f32; 2]>,
    mixture: Vec<[f32; 2]>,
    ignition: Vec<[f32; 2]>,
    boost_shape: Vec<[f32; 2]>,
    /// Newton-metres, in place of all of this.
    torque: Vec<[f32; 2]>,
}

/// What an engine does at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Running {
    /// Newton-metres and watts at the crank.
    pub torque: f32,
    pub power: f32,
    /// Bar over the air about it.
    pub boost: f32,
    /// Air to fuel against what burns all of both: below 1 is rich.
    pub mixture: f32,
    /// Octane it is short of; below 0 it has some to spare.
    pub knock: f32,
    /// Kilograms of fuel a second.
    pub fuel: f32,
    /// Watts that warm it.
    pub waste: f32,
}

impl Engine {
    pub(crate) fn new(
        values: &BTreeMap<String, f32>,
        curves: &BTreeMap<String, Vec<[f32; 2]>>,
    ) -> Self {
        let number = |own: &str| {
            let name = format!("engine.{own}");
            let given = values.get(&name).copied().filter(|v| v.is_finite());
            given.or_else(|| base(&name)).unwrap_or(0.0)
        };
        let over = |own: &str, least: f32| number(own).max(least);
        let of = |own: &str, usual: &[[f32; 2]]| {
            let given = curves.get(&format!("engine.{own}"));
            given.cloned().unwrap_or_else(|| usual.to_vec())
        };
        let idle = over("idle", 1.0);
        Self {
            cylinders: over("cylinders", 0.0),
            bore: over("bore", 0.0),
            stroke: over("stroke", 0.0),
            compression: over("compression", 1.0),
            boost: over("boost", -1.0),
            boost_rpm: over("boost_rpm", 0.0),
            charge_cooling: number("charge_cooling").clamp(0.0, 1.0),
            restriction: number("restriction").clamp(0.0, 1.0),
            octane: over("octane", 0.0),
            idle,
            limit: over("limit", idle + 1.0),
            friction: over("friction", 0.0),
            efficiency: over("efficiency", 0.0),
            output: over("output", 0.0),
            heat_capacity: over("heat_capacity", 1.0),
            cooling: over("cooling", 0.0),
            cooling_by_speed: over("cooling_by_speed", 0.0),
            max_heat: over("max_heat", 1.0),
            strokes: if number("strokes") < 3.0 { 2.0 } else { 4.0 },
            air: over("air_temperature", -80.0),
            airflow: of(
                "airflow",
                &[
                    [500.0, 0.6],
                    [1500.0, 0.76],
                    [3000.0, 0.87],
                    [4500.0, 0.92],
                    [6000.0, 0.85],
                    [7500.0, 0.7],
                ],
            ),
            mixture: of("mixture", &[[0.0, 0.9]]),
            ignition: of("ignition", &[[0.0, 0.0]]),
            boost_shape: of("boost_shape", &[]),
            torque: of("torque", &[]),
        }
    }

    /// Cubic metres.
    pub fn displacement(&self) -> f32 {
        self.cylinders * self.stroke * self.bore * self.bore * std::f32::consts::FRAC_PI_4
    }

    /// What holds it back at a speed with the throttle closed, newton-metres.
    pub fn holds_back(&self, rpm: f32) -> f32 {
        if !self.torque.is_empty() {
            return 0.0;
        }
        let speed = rpm.max(0.0) / 1000.0;
        let pressure = (0.97 + 0.15 * speed + 0.05 * speed * speed) * 1e5;
        pressure * self.displacement() / FOUR_PI * self.friction
    }

    /// What it does at a speed and a throttle from 0 to 1, as hot as it is, in air of a warmth.
    pub fn run(&self, rpm: f32, throttle: f32, heat: f32, air: f32) -> Running {
        let turns = rpm.max(0.0);
        let throttle = throttle.clamp(0.0, 1.0);
        let speed = turns * std::f32::consts::PI / 30.0;
        if !self.torque.is_empty() {
            let torque = curve(&self.torque, turns) * self.output * throttle;
            let power = torque * speed;
            return Running {
                torque,
                power,
                mixture: 1.0,
                knock: -self.octane,
                waste: power.abs() * 0.1,
                ..Running::default()
            };
        }
        // What blows it comes up with the cube of the speed, as a turbine's does.
        let blown = match self.boost_shape.is_empty() {
            true => {
                let share = (turns / self.boost_rpm.max(1.0)).min(1.0);
                share * share * share
            }
            false => curve(&self.boost_shape, turns).max(0.0),
        };
        let boost = self.boost * blown * throttle;
        let presses = ((AIR + boost * 1e5) / AIR).max(0.05);
        let outside = (air + 273.15).max(150.0);
        let squeezed = outside * (1.0 + (libm::powf(presses, 0.283) - 1.0) / 0.72);
        let taken_in = squeezed - (squeezed - outside).max(0.0) * self.charge_cooling;
        let density = presses * (1.0 - self.restriction) * AIR / (287.0 * taken_in);
        let filled = curve(&self.airflow, turns).max(0.0);
        let mass = filled * density * self.displacement() * throttle;
        let mixture = curve(&self.mixture, turns).clamp(0.4, 3.0);
        let early = curve(&self.ignition, turns).clamp(-60.0, 60.0);

        let off = mixture - 0.88;
        let burns = (1.0 - if off > 0.0 { 2.0 } else { 1.4 } * off * off).max(0.0);
        let timed = (1.0 - 0.0008 * early * early).max(0.0);
        let needs = 95.0
            + 4.0 * (self.compression - 11.0)
            + 12.0 * (presses - 1.0)
            + early
            + 0.15 * (taken_in - outside)
            + 0.3 * (heat - 95.0).max(0.0)
            - 25.0 * (1.0 - mixture);
        let knock = needs - self.octane;
        let held = (1.0 - 0.02 * knock.max(0.0)).max(0.5);
        // The share of the heat that the squeezing lets do work, less what no formula here counts.
        let share = (1.0 - libm::powf(self.compression, -0.3)) * 0.82 * self.efficiency;
        // Once in two turns, or in each.
        let round = if self.strokes < 3.0 {
            FOUR_PI / 2.0
        } else {
            FOUR_PI
        };
        let pushes = mass * ENERGY * share * burns * timed * held * self.output / round;
        let torque = pushes - self.holds_back(turns);
        let cycles = speed / round;
        Running {
            torque,
            power: torque * speed,
            boost,
            mixture,
            knock: if throttle > 0.0 { knock } else { -self.octane },
            fuel: mass / (TO_FUEL * mixture) * cycles,
            waste: mass * ENERGY * cycles * 0.3,
        }
    }

    /// Its torque with the throttle open, warm, as a vehicle has it: `(rpm, newton-metres)`.
    pub fn torque_curve(&self) -> Vec<[f32; 2]> {
        const POINTS: u32 = 24;
        (0..=POINTS)
            .map(|i| {
                let rpm = self.idle + (self.limit - self.idle) * i as f32 / POINTS as f32;
                [
                    rpm,
                    self.run(rpm, 1.0, THERMOSTAT, self.air).torque.max(0.0),
                ]
            })
            .collect()
    }

    /// The most torque and the most power it gives between idling and its limit, each after the
    /// speed it does at.
    pub fn peaks(&self) -> ([f32; 2], [f32; 2]) {
        let mut peaks = ([self.idle, 0.0], [self.idle, 0.0]);
        for i in 0..=200u8 {
            let rpm = self.idle + (self.limit - self.idle) * f32::from(i) / 200.0;
            let now = self.run(rpm, 1.0, THERMOSTAT, self.air);
            if now.torque > peaks.0[1] {
                peaks.0 = [rpm, now.torque];
            }
            if now.power > peaks.1[1] {
                peaks.1 = [rpm, now.power];
            }
        }
        peaks
    }

    /// How hot it is a little later, going along at metres a second.
    pub fn warm(&self, heat: f32, waste: f32, speed: f32, air: f32, seconds: f32) -> f32 {
        // The thermostat lets little through until it is warm.
        let open = ((heat - THERMOSTAT + 5.0) / 10.0).clamp(0.08, 1.0);
        let cools = (self.cooling + self.cooling_by_speed * speed.abs()) * open;
        // Where it would end, and how near it comes: steady at any step.
        let end = air + waste / cools.max(1e-3);
        end + (heat - end) * libm::expf(-cools * seconds / self.heat_capacity)
    }
}
