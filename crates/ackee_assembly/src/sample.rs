//! What an assembly would do, asked without a world.

use ackee_scene::vehicle::VehicleDesc;
use ackee_vehicle::curve;

use crate::Built;

/// Under what it is asked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Input {
    /// The first and the last x.
    pub from: f32,
    pub to: f32,
    pub throttle: f32,
    /// Degrees of the engine, and of the air.
    pub heat: f32,
    pub air: f32,
    /// The gear, and the best one at 0.
    pub gear: u32,
}

/// `count` points of a curve, by what it is called:
///
/// - `engine.torque`, `engine.power`, `engine.boost`, `engine.knock` and `engine.fuel` by
///   revolutions a minute;
/// - `vehicle.force`, what the driven wheels push with, and `vehicle.drag`, `vehicle.down_front`
///   and `vehicle.down_rear`, newtons by metres a second;
/// - any other is the assembly's curve of that name.
///
/// Empty where it has none such.
pub fn sample(
    built: &Built,
    vehicle: Option<&VehicleDesc>,
    what: &str,
    input: &Input,
    count: usize,
) -> Vec<[f32; 2]> {
    let of = |f: &dyn Fn(f32) -> f32| -> Vec<[f32; 2]> {
        let last = count.saturating_sub(1).max(1) as f32;
        (0..count)
            .map(|i| {
                let x = input.from + (input.to - input.from) * (i as f32 / last);
                [x, f(x)]
            })
            .collect()
    };
    let engine = built.engine.as_ref();
    let run = |rpm: f32| match engine {
        Some(engine) => engine.run(rpm, input.throttle, input.heat, input.air),
        None => crate::Running::default(),
    };
    let named = what.strip_prefix("engine.").filter(|_| engine.is_some());
    match named {
        Some("torque") => return of(&|x| run(x).torque),
        Some("power") => return of(&|x| run(x).power),
        Some("boost") => return of(&|x| run(x).boost),
        Some("knock") => return of(&|x| run(x).knock),
        Some("fuel") => return of(&|x| run(x).fuel),
        _ => {}
    }
    if let (Some(own), Some(desc)) = (what.strip_prefix("vehicle."), vehicle) {
        let aero = desc.dynamics.as_ref().map(|d| &d.aero);
        // Half the air's weight, as the solving has it.
        let pressed = |area: f32, v: f32| 0.5 * 1.225 * area * v * v;
        let wings = |f: &dyn Fn(&ackee_scene::vehicle_dynamics::AeroSurfaceDesc) -> f32| {
            aero.map_or(0.0, |a| a.surfaces.iter().map(|w| f(w) * w.angle).sum())
        };
        match own {
            "force" => return of(&|v| force(desc, input, v, &run, engine.is_some())),
            "drag" => {
                let area = aero.map_or(0.0, |a| a.drag) + wings(&|w| w.drag);
                return of(&|v| pressed(area, v));
            }
            "down_front" => {
                let area = aero.map_or(0.0, |a| a.down_front) + wings(&|w| w.down * w.front);
                return of(&|v| pressed(area, v));
            }
            "down_rear" => {
                let area = aero.map_or(0.0, |a| a.down_rear) + wings(&|w| w.down * (1.0 - w.front));
                return of(&|v| pressed(area, v));
            }
            _ => {}
        }
    }
    match built.curves.get(what) {
        Some(points) => of(&|x| curve(points, x)),
        None => Vec::new(),
    }
}

/// Newtons the driven wheels push with at a speed, with all the grip there could be.
fn force(
    desc: &VehicleDesc,
    input: &Input,
    speed: f32,
    run: &dyn Fn(f32) -> crate::Running,
    runs: bool,
) -> f32 {
    let Some(wheel) = desc.wheels.iter().find(|w| w.driven) else {
        return 0.0;
    };
    let efficiency = desc
        .dynamics
        .as_ref()
        .map_or(1.0, |d| d.drivetrain.efficiency);
    let gears = desc.gears.iter().enumerate();
    gears
        .filter(|(i, _)| input.gear == 0 || *i + 1 == input.gear as usize)
        .filter_map(|(_, gear)| {
            let ratio = gear * desc.final_drive;
            let rpm = speed / wheel.radius * ratio * 30.0 / std::f32::consts::PI;
            // Too fast for the gear; too slow, and the clutch slips.
            (rpm <= desc.engine.max_rpm).then(|| {
                let rpm = rpm.max(desc.engine.idle_rpm);
                let torque = match runs {
                    true => run(rpm).torque,
                    false => curve(&desc.engine.torque_curve, rpm) * input.throttle,
                };
                torque * ratio * efficiency / wheel.radius
            })
        })
        .fold(0.0, f32::max)
}
