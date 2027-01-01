//! From the engine to the wheels: the clutch, the gears and the differentials of one small step.

use ackee_scene::vehicle_dynamics::{DifferentialDesc, DifferentialKind};

/// Radians a second to revolutions a minute.
pub const RPM: f32 = 60.0 / std::f32::consts::TAU;

/// A driven wheel as the drive sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Output {
    /// Which driven axle it is on, and the share of the drive it takes.
    pub axle: usize,
    pub share: f32,
    /// Radians a second, kilogram square metres, and the newton-metres the ground turns it with.
    pub spin: f32,
    pub inertia: f32,
    pub ground: f32,
    /// Newton-metres the drive turns it with: what [`turn`] finds.
    pub torque: f32,
}

/// The engine and the clutch of one small step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crank {
    /// Radians a second, and kilogram square metres.
    pub speed: f32,
    pub inertia: f32,
    /// Newton-metres it makes.
    pub torque: f32,
    /// Newton-metres the clutch holds as far down as it is.
    pub holds: f32,
    /// How many times the engine turns for one turn of the wheels, below 0 in reverse; 0 in
    /// neutral.
    pub ratio: f32,
    pub efficiency: f32,
}

/// Turns the crank and finds what reaches each wheel. The clutch carries just what makes both its
/// sides turn as one by the end of the step, or as much as it holds. Answers that, newton-metres.
pub fn turn(
    crank: &mut Crank,
    outputs: &mut [Output],
    axles: &[DifferentialDesc],
    centre: &DifferentialDesc,
    dt: f32,
) -> f32 {
    let g = crank.ratio;
    let carried = if g != 0.0 && crank.holds > 0.0 && !outputs.is_empty() {
        let mut shaft = 0.0;
        let mut gains = 0.0;
        let mut ease = 0.0;
        for o in outputs.iter() {
            shaft += o.share * o.spin;
            gains += o.share * o.ground / o.inertia;
            ease += o.share * o.share / o.inertia;
        }
        let apart = crank.speed - shaft * g;
        let pulls = crank.torque / crank.inertia - gains * g;
        let both = 1.0 / crank.inertia + ease * g * g * crank.efficiency;
        ((apart / dt + pulls) / both).clamp(-crank.holds, crank.holds)
    } else {
        0.0
    };
    crank.speed = (crank.speed + dt * (crank.torque - carried) / crank.inertia).max(0.0);
    let through = carried * g * crank.efficiency;
    for o in outputs.iter_mut() {
        o.torque = through * o.share;
    }
    // Driven or held back, as the wheels turn.
    let drives = carried >= 0.0;
    for (axle, differential) in axles.iter().enumerate() {
        let on: Vec<usize> = (0..outputs.len())
            .filter(|&i| outputs[i].axle == axle)
            .collect();
        let sides: Vec<(f32, f32)> = on
            .iter()
            .map(|&i| (next(&outputs[i], dt), outputs[i].inertia))
            .collect();
        let torque: f32 = on.iter().map(|&i| outputs[i].torque).sum();
        let given = even_out(&sides, holds(differential, torque, drives), dt);
        for (&i, given) in on.iter().zip(given) {
            outputs[i].torque += given;
        }
    }
    if axles.len() > 1 {
        let sides: Vec<(f32, f32)> = (0..axles.len())
            .map(|axle| {
                let on = || outputs.iter().filter(move |o| o.axle == axle);
                let inertia: f32 = on().map(|o| o.inertia).sum();
                let momentum: f32 = on().map(|o| next(o, dt) * o.inertia).sum();
                (momentum / inertia.max(1e-6), inertia)
            })
            .collect();
        let given = even_out(&sides, holds(centre, through, drives), dt);
        for o in outputs.iter_mut() {
            o.torque += given[o.axle] * o.inertia / sides[o.axle].1.max(1e-6);
        }
    }
    carried
}

fn next(o: &Output, dt: f32) -> f32 {
    o.spin + dt * (o.torque + o.ground) / o.inertia
}

/// The most a differential moves from one side to another.
fn holds(differential: &DifferentialDesc, torque: f32, drives: bool) -> f32 {
    match differential.kind {
        DifferentialKind::Open => 0.0,
        DifferentialKind::Locked => f32::INFINITY,
        DifferentialKind::Limited => {
            let ramp = if drives {
                differential.power
            } else {
                differential.coast
            };
            differential.preload + ramp * torque.abs()
        }
    }
}

/// The torques that bring sides of `(speed, inertia)` to one speed by the end of a step, or as
/// near as `most` allows. They add up to nothing.
fn even_out(sides: &[(f32, f32)], most: f32, dt: f32) -> Vec<f32> {
    if sides.len() < 2 || most <= 0.0 {
        return vec![0.0; sides.len()];
    }
    let inertia: f32 = sides.iter().map(|s| s.1).sum();
    let speed = sides.iter().map(|s| s.0 * s.1).sum::<f32>() / inertia.max(1e-6);
    let wanted: Vec<f32> = (sides.iter()).map(|s| s.1 * (speed - s.0) / dt).collect();
    let largest = wanted.iter().fold(0.0f32, |a, t| a.max(t.abs()));
    let share = if largest > most { most / largest } else { 1.0 };
    wanted.into_iter().map(|t| t * share).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.001;

    fn pair(left: f32, right: f32) -> Vec<Output> {
        [left, right]
            .map(|ground| Output {
                share: 0.5,
                inertia: 1.0,
                ground,
                ..Output::default()
            })
            .to_vec()
    }

    fn crank() -> Crank {
        Crank {
            speed: 300.0,
            inertia: 0.2,
            torque: 200.0,
            holds: 400.0,
            ratio: 10.0,
            efficiency: 1.0,
        }
    }

    fn run(kind: DifferentialKind, ground: (f32, f32), steps: u32) -> (Crank, Vec<Output>) {
        let axle = [DifferentialDesc {
            kind,
            preload: 50.0,
            power: 0.1,
            coast: 0.1,
        }];
        let (mut crank, mut wheels) = (crank(), pair(ground.0, ground.1));
        for _ in 0..steps {
            turn(&mut crank, &mut wheels, &axle, &axle[0], DT);
            for w in &mut wheels {
                w.spin = next(w, DT);
            }
        }
        (crank, wheels)
    }

    #[test]
    fn the_clutch_slips_and_then_holds() {
        let (slipping, wheels) = run(DifferentialKind::Open, (0.0, 0.0), 1);
        assert!((wheels[0].torque - 2_000.0).abs() < 0.5);
        assert!(slipping.speed < 300.0);
        let (held, wheels) = run(DifferentialKind::Open, (0.0, 0.0), 200);
        let shaft = (wheels[0].spin + wheels[1].spin) * 0.5 * 10.0;
        assert!((held.speed - shaft).abs() < 0.05, "{} {shaft}", held.speed);
    }

    #[test]
    fn an_open_differential_spins_the_free_wheel_and_a_locked_one_does_not() {
        // The left wheel is held back hard, the right is in the air.
        let apart = |kind| {
            let (_, w) = run(kind, (-900.0, 0.0), 100);
            w[1].spin - w[0].spin
        };
        let (open, limited, locked) = (
            apart(DifferentialKind::Open),
            apart(DifferentialKind::Limited),
            apart(DifferentialKind::Locked),
        );
        assert!(open > 50.0, "{open}");
        assert!(limited < open && limited > locked, "{limited}");
        assert!(locked.abs() < 0.01, "{locked}");
    }

    #[test]
    fn evening_out_makes_no_torque_of_its_own() {
        for most in [30.0, f32::INFINITY] {
            let given = even_out(&[(10.0, 1.0), (4.0, 2.0), (0.0, 1.0)], most, DT);
            assert!(given.iter().sum::<f32>().abs() < 0.01);
        }
    }
}
