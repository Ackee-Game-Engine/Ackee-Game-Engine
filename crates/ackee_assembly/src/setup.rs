//! A vehicle's numbers by name: what can be adjusted on one with `dynamics`, in real units.

use ackee_scene::vehicle::{VehicleDesc, WheelDesc};
use ackee_scene::vehicle_dynamics::{AxleDesc, DifferentialKind, DynamicsDesc};
use ackee_vehicle::Spec;

use crate::Built;

/// The most gears there are names for, and wings.
pub const GEARS: usize = 10;
pub const WINGS: usize = 8;

/// An axle's own numbers.
const AXLE: [&str; 19] = [
    "pressure",
    "camber",
    "camber_gain",
    "toe",
    "spring",
    "bump",
    "rebound",
    "bump_stop",
    "bar",
    "ride_height",
    "hub_mass",
    "spin_inertia",
    "drive_share",
    "preload",
    "power_lock",
    "coast_lock",
    "radius",
    "travel",
    "rest_length",
];

/// A whole vehicle's.
const VEHICLE: [&str; 26] = [
    "gears",
    "reverse",
    "final_drive",
    "shift_up",
    "shift_down",
    "shift_time",
    "clutch",
    "engine_inertia",
    "efficiency",
    "brake_torque",
    "brake_bias",
    "handbrake",
    "brake_heat_capacity",
    "brake_cooling",
    "brake_cooling_by_speed",
    "steer_degrees",
    "steer_speed",
    "steer_ratio",
    "ackermann",
    "trail",
    "drag",
    "down_front",
    "down_rear",
    "side",
    "centre_preload",
    "centre_lock",
];

/// Which axles a name is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    All,
    Front,
    /// Every one behind the first.
    Rear,
    One(usize),
}

impl Of {
    fn has(self, axle: usize) -> bool {
        match self {
            Self::All => true,
            Self::Front => axle == 0,
            Self::Rear => axle > 0,
            Self::One(own) => axle == own,
        }
    }

    /// Later ones are about fewer axles, and count over the earlier.
    fn order(self) -> u8 {
        match self {
            Self::All => 0,
            Self::Front | Self::Rear => 1,
            Self::One(_) => 2,
        }
    }
}

fn axle_name(name: &str) -> Option<(Of, &str)> {
    let (which, own) = name.split_once('.')?;
    let of = match which {
        "axles" => Of::All,
        "front" => Of::Front,
        "rear" => Of::Rear,
        _ => Of::One(
            which
                .strip_prefix("axle")?
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?,
        ),
    };
    Some((of, own))
}

/// Whether a name is one of a vehicle's numbers.
pub fn is_name(name: &str) -> bool {
    match name.strip_prefix("vehicle.") {
        Some(own) => VEHICLE.contains(&own) || gear(own).is_some() || wing(own).is_some(),
        None => axle_name(name).is_some_and(|(_, own)| AXLE.contains(&own)),
    }
}

fn numbered(own: &str, word: &str, most: usize) -> Option<usize> {
    let n: usize = own.strip_prefix(word)?.parse().ok()?;
    (1..=most).contains(&n).then(|| n - 1)
}

fn gear(own: &str) -> Option<usize> {
    numbered(own, "gear", GEARS)
}

fn wing(own: &str) -> Option<usize> {
    numbered(own, "wing", WINGS)
}

/// One of an axle's numbers. Its wheels' are all the same: `None` is for them.
fn of_axle<'a>(axle: &'a mut AxleDesc, own: &str) -> Option<&'a mut f32> {
    Some(match own {
        "pressure" => &mut axle.pressure,
        "camber" => &mut axle.camber,
        "camber_gain" => &mut axle.camber_gain,
        "toe" => &mut axle.toe,
        "spring" => &mut axle.spring,
        "bump" => &mut axle.bump,
        "rebound" => &mut axle.rebound,
        "bump_stop" => &mut axle.bump_stop,
        "bar" => &mut axle.bar,
        "ride_height" => &mut axle.ride_height,
        "hub_mass" => &mut axle.hub_mass,
        "spin_inertia" => &mut axle.spin_inertia,
        "drive_share" => &mut axle.drive_share,
        "preload" => &mut axle.differential.preload,
        "power_lock" => &mut axle.differential.power,
        "coast_lock" => &mut axle.differential.coast,
        _ => return None,
    })
}

fn of_wheel<'a>(wheel: &'a mut WheelDesc, own: &str) -> Option<&'a mut f32> {
    Some(match own {
        "radius" => &mut wheel.radius,
        "travel" => &mut wheel.travel,
        "rest_length" => &mut wheel.rest_length,
        _ => return None,
    })
}

fn of_vehicle<'a>(desc: &'a mut VehicleDesc, own: &str) -> Option<&'a mut f32> {
    match own {
        "reverse" => return Some(&mut desc.reverse),
        "final_drive" => return Some(&mut desc.final_drive),
        "shift_up" => return Some(&mut desc.shift_up_rpm),
        "shift_down" => return Some(&mut desc.shift_down_rpm),
        "steer_degrees" => return Some(&mut desc.max_steer_degrees),
        "steer_speed" => return Some(&mut desc.steer_speed),
        _ => {}
    }
    if let Some(gear) = gear(own) {
        return desc.gears.get_mut(gear);
    }
    let d = desc.dynamics.as_mut()?;
    if let Some(wing) = wing(own) {
        return d.aero.surfaces.get_mut(wing).map(|w| &mut w.angle);
    }
    Some(match own {
        "shift_time" => &mut d.drivetrain.shift_time,
        "clutch" => &mut d.drivetrain.clutch,
        "engine_inertia" => &mut d.drivetrain.engine_inertia,
        "efficiency" => &mut d.drivetrain.efficiency,
        "brake_torque" => &mut d.brakes.torque,
        "brake_bias" => &mut d.brakes.bias,
        "handbrake" => &mut d.brakes.handbrake,
        "brake_heat_capacity" => &mut d.brakes.heat_capacity,
        "brake_cooling" => &mut d.brakes.cooling,
        "brake_cooling_by_speed" => &mut d.brakes.cooling_by_speed,
        "steer_ratio" => &mut d.steering.ratio,
        "ackermann" => &mut d.steering.ackermann,
        "trail" => &mut d.steering.trail,
        "drag" => &mut d.aero.drag,
        "down_front" => &mut d.aero.down_front,
        "down_rear" => &mut d.aero.down_rear,
        "side" => &mut d.aero.side,
        "centre_preload" => &mut d.drivetrain.centre.preload,
        "centre_lock" => &mut d.drivetrain.centre.power,
        _ => return None,
    })
}

/// What a number may be at all, whatever asks for it.
fn sound(own: &str, v: f32) -> f32 {
    match own {
        "camber" | "camber_gain" | "toe" | "ride_height" | "trail" | "ackermann" | "down_front"
        | "down_rear" => v,
        "brake_bias" | "power_lock" | "coast_lock" | "centre_lock" => v.clamp(0.0, 1.0),
        "efficiency" => v.clamp(0.05, 1.0),
        "radius" | "rest_length" | "spin_inertia" | "engine_inertia" => v.max(0.005),
        "hub_mass"
        | "final_drive"
        | "reverse"
        | "steer_ratio"
        | "brake_heat_capacity"
        | "steer_speed" => v.max(0.01),
        _ if own.starts_with("wing") => v,
        _ => v.max(0.0),
    }
}

/// Says every axle outright, in the order they are in.
fn say_axles(desc: &mut VehicleDesc) {
    if let Some(dynamics) = &desc.dynamics {
        let axles = Spec::new(desc, dynamics, &[]).axles;
        desc.dynamics
            .get_or_insert_with(DynamicsDesc::default)
            .axles = axles;
    }
}

/// Several of a vehicle's numbers; an axle's own is the first's that the name is about. `None` for a
/// name that is none, and where the vehicle has nothing of that name.
pub fn many<const N: usize>(desc: &VehicleDesc, names: [&str; N]) -> [Option<f32>; N] {
    let mut desc = desc.clone();
    say_axles(&mut desc);
    names.map(|name| {
        if let Some(own) = name.strip_prefix("vehicle.") {
            return match own {
                "gears" => Some(desc.gears.len() as f32),
                _ => of_vehicle(&mut desc, own).copied(),
            };
        }
        let (of, own) = axle_name(name)?;
        let axles = &mut desc.dynamics.as_mut()?.axles;
        let (_, axle) = (axles.iter_mut().enumerate()).find(|(i, _)| of.has(*i))?;
        let first = *axle.wheels.first()?;
        if let Some(value) = of_axle(axle, own) {
            return Some(*value);
        }
        of_wheel(desc.wheels.get_mut(first as usize)?, own).copied()
    })
}

/// One of a vehicle's numbers, as [`many`] has it.
pub fn get(desc: &VehicleDesc, name: &str) -> Option<f32> {
    many(desc, [name])[0]
}

/// Changes one of a vehicle's numbers, on every axle the name is about, to what `to` makes of it.
/// What the first came to; `None` as [`many`] has it.
fn change(desc: &mut VehicleDesc, name: &str, to: &dyn Fn(f32) -> f32) -> Option<f32> {
    let held = |own: &str, was: f32| {
        let new = to(was);
        sound(own, if new.is_finite() { new } else { was })
    };
    if let Some(own) = name.strip_prefix("vehicle.") {
        if own == "gears" {
            let count = held(own, desc.gears.len() as f32).clamp(1.0, GEARS as f32) as usize;
            let last = desc.gears.last().copied().unwrap_or(1.0);
            desc.gears.resize(count, last);
            return Some(count as f32);
        }
        let value = of_vehicle(desc, own)?;
        *value = held(own, *value);
        return Some(*value);
    }
    let (of, own) = axle_name(name)?;
    say_axles(desc);
    let VehicleDesc {
        wheels, dynamics, ..
    } = desc;
    let mut first = None;
    for (_, axle) in (dynamics.as_mut()?.axles.iter_mut().enumerate()).filter(|(i, _)| of.has(*i)) {
        if let Some(value) = of_axle(axle, own) {
            *value = held(own, *value);
            first = first.or(Some(*value));
            let limited = matches!(own, "preload" | "power_lock" | "coast_lock");
            if limited && *value > 0.0 && axle.differential.kind == DifferentialKind::Open {
                axle.differential.kind = DifferentialKind::Limited;
            }
            continue;
        }
        for &wheel in &axle.wheels {
            if let Some(value) = (wheels.get_mut(wheel as usize)).and_then(|w| of_wheel(w, own)) {
                *value = held(own, *value);
                first = first.or(Some(*value));
            }
        }
    }
    first
}

/// Sets one of a vehicle's numbers. Whether it has one of that name.
pub fn set(desc: &mut VehicleDesc, name: &str, value: f32) -> bool {
    value.is_finite() && change(desc, name, &|_| value).is_some()
}

/// Sets a vehicle up by what an assembly comes to, and says in it what the numbers came to.
pub(crate) fn apply(built: &mut Built, desc: &mut VehicleDesc) {
    if built.changes.keys().any(|name| axle_name(name).is_some()) {
        say_axles(desc);
    }
    // How many gears there are before what they are, and an axle's own after what all have.
    let order = |name: &str| match axle_name(name) {
        Some((of, _)) if !name.starts_with("vehicle.") => of.order(),
        _ => u8::from(name != "vehicle.gears"),
    };
    let mut names: Vec<&String> = built.changes.keys().filter(|name| is_name(name)).collect();
    names.sort_by_key(|name| order(name));
    let mut came = Vec::new();
    for name in names {
        let changed = &built.changes[name];
        if let Some(value) = change(desc, name, &|base| changed.of(base)) {
            came.push((name.clone(), value));
        }
    }
    built.values.extend(came);
    let tyres: Vec<(Of, &String)> = (built.files.iter())
        .filter_map(|(name, file)| match axle_name(name)? {
            (of, "tyre") => Some((of, file)),
            _ => None,
        })
        .collect();
    if !tyres.is_empty() {
        say_axles(desc);
        for order in 0..3 {
            for (of, file) in tyres.iter().filter(|(of, _)| of.order() == order) {
                let axles = desc
                    .dynamics
                    .iter_mut()
                    .flat_map(|d| d.axles.iter_mut().enumerate());
                for (_, axle) in axles.filter(|(i, _)| of.has(*i)) {
                    axle.tyre.clone_from(file);
                }
            }
        }
    }
    if let Some(engine) = &built.engine {
        desc.engine.torque_curve = engine.torque_curve();
        desc.engine.idle_rpm = engine.idle;
        desc.engine.max_rpm = engine.limit;
        // A gearbox that changes for itself does before the limit, and well after idling.
        if !built.changes.contains_key("vehicle.shift_up") {
            desc.shift_up_rpm = engine.idle + (engine.limit - engine.idle) * 0.92;
        }
        if !built.changes.contains_key("vehicle.shift_down") {
            desc.shift_down_rpm = engine.idle + (engine.limit - engine.idle) * 0.3;
        }
        if let Some(d) = &mut desc.dynamics {
            let (still, fast) = (engine.holds_back(0.0), engine.holds_back(engine.limit));
            d.drivetrain.friction = still;
            d.drivetrain.friction_by_speed = (fast - still) / (engine.limit / 1000.0);
        }
    }
}
