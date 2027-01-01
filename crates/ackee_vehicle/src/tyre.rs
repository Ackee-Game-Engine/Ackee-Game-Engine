//! What a tyre does where it meets the ground: Pacejka's curve over both slips at once.
//!
//! The slip along and the slip across are each put in terms of the grip there is that way, and the
//! curve is taken over the two together, so the force never leaves the friction ellipse and is
//! smooth all round it. What a tyre is given at one load, warmth, pressure and wear is carried to
//! the ones it has.

use ackee_scene::vehicle_dynamics::{SurfaceMaterial, TyreDesc};

/// The state a tyre is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Condition {
    /// Degrees Celsius of its tread and of its body.
    pub tread: f32,
    pub body: f32,
    /// Kilopascals when cold.
    pub pressure: f32,
    /// From 0, new, to 1, worn out.
    pub wear: f32,
}

/// The degrees a pressure is called cold at.
pub const COLD: f32 = 20.0;

impl Condition {
    pub fn new(tyre: &TyreDesc, air: f32) -> Self {
        Self {
            tread: air,
            body: air,
            pressure: tyre.pressure * 0.87,
            wear: 0.0,
        }
    }

    /// Kilopascals as warm as it is.
    pub fn pressure_now(&self) -> f32 {
        // A gauge reads from the air's own pressure up.
        const AIR: f32 = 101.3;
        const ZERO: f32 = 273.15;
        ((self.pressure + AIR) * (self.body + ZERO) / (COLD + ZERO) - AIR).max(0.0)
    }
}

/// The share of its grip that a tyre has as it is, on ground as it is.
pub fn grip_left(
    tyre: &TyreDesc,
    condition: &Condition,
    surface: &SurfaceMaterial,
    wetness: f32,
) -> f32 {
    let heat = (condition.tread - tyre.best_heat) / tyre.heat_width;
    let heat = (1.0 - tyre.heat_loss * heat * heat).max(tyre.heat_least);
    let pressure = condition.pressure_now() / tyre.pressure - 1.0;
    let pressure = (1.0 - tyre.pressure_loss * pressure * pressure).max(0.3);
    let wear = 1.0 - tyre.wear_loss * condition.wear * condition.wear;
    let wet = 1.0 + (tyre.wet_grip * surface.wet_grip - 1.0) * wetness.clamp(0.0, 1.0);
    (heat * pressure * wear * wet * surface.grip).max(0.0)
}

/// What the ground pushes a tyre with.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Push {
    /// Newtons the way it points, and to its right.
    pub along: f32,
    pub across: f32,
    /// Newton-metres about the ground's normal, turning it to the left.
    pub turning: f32,
    /// How far along the curve it is: it holds the most at about 2, and slides past that.
    pub slide: f32,
}

/// The most newtons a tyre holds along and across.
pub fn most(tyre: &TyreDesc, load: f32, grip: f32) -> (f32, f32) {
    let less = 1.0 - tyre.load_sensitivity * (load / tyre.load - 1.0);
    let share = less.clamp(0.3, 1.5) * grip * load;
    (tyre.grip_along * share, tyre.grip_across * share)
}

/// How far a slip across makes it go along the curve at a load, for each radian: the cornering
/// stiffness grows with the load and levels off.
fn stiffness_across(tyre: &TyreDesc, load: f32) -> f32 {
    // Most at 1.8 times the load it is given at.
    let curve = |x: f32| libm::sinf(2.0 * libm::atanf(x / 1.8));
    tyre.stiffness_across * tyre.load * curve(load / tyre.load) / curve(1.0)
}

/// What a tyre pushes with at a slip along (the share faster than the ground that it turns), a
/// slip across (the tangent of the angle it slides at, to the left) and a lean to the right in
/// radians, with `load` newtons on it and `grip` of its grip left.
pub fn push(tyre: &TyreDesc, load: f32, slip: f32, drift: f32, lean: f32, grip: f32) -> Push {
    let (most_along, most_across) = most(tyre, load, grip);
    if load <= 0.0 || most_along <= 0.0 || most_across <= 0.0 {
        return Push::default();
    }
    let along = tyre.stiffness_along * load * slip / most_along;
    let across =
        (stiffness_across(tyre, load) * drift + tyre.camber_stiffness * load * lean) / most_across;
    let slide = (along * along + across * across).sqrt();
    if slide < 1e-6 {
        return Push::default();
    }
    let shape =
        (tyre.shape_along * along * along + tyre.shape_across * across * across) / (slide * slide);
    // Over the shape, so that the curve starts at the stiffness.
    let x = slide / shape;
    let bent = x - tyre.curvature * (x - libm::atanf(x));
    let share = libm::sinf(shape * libm::atanf(bent));
    let push_across = most_across * share * across / slide;
    let trail = tyre.trail * (1.0 - slide / 3.0).max(0.0) * (load / tyre.load).sqrt();
    Push {
        along: most_along * share * along / slide,
        across: push_across,
        // The push is behind the middle: to the right there turns the tyre to the left.
        turning: push_across * trail,
        slide,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warm(tyre: &TyreDesc) -> Condition {
        Condition {
            tread: tyre.best_heat,
            body: 60.0,
            ..Condition::new(tyre, 20.0)
        }
    }

    #[test]
    fn it_grips_most_at_some_slip_and_less_past_it() {
        let tyre = TyreDesc::default();
        let at = |drift: f32| push(&tyre, 4_000.0, 0.0, drift, 0.0, 1.0).across;
        let peak = (1..200).map(|i| at(i as f32 * 0.005)).fold(0.0, f32::max);
        assert!((peak - 4_400.0).abs() < 20.0, "{peak}");
        assert!(at(0.02) > 1_000.0 && at(0.02) < peak * 0.5);
        assert!(at(1.0) < peak * 0.95);
        assert_eq!(at(-0.05), -at(0.05));
    }

    #[test]
    fn braking_takes_from_cornering() {
        let tyre = TyreDesc::default();
        let free = push(&tyre, 4_000.0, 0.0, 0.1, 0.0, 1.0);
        let both = push(&tyre, 4_000.0, -0.15, 0.1, 0.0, 1.0);
        assert!(both.across < free.across * 0.8);
        let (along, across) = most(&tyre, 4_000.0, 1.0);
        for slip in -20..20 {
            for drift in -20..20 {
                let p = push(
                    &tyre,
                    4_000.0,
                    slip as f32 * 0.03,
                    drift as f32 * 0.03,
                    0.0,
                    1.0,
                );
                let out = (p.along / along).powi(2) + (p.across / across).powi(2);
                assert!(out <= 1.0 + 1e-4, "{out}");
            }
        }
    }

    #[test]
    fn more_load_holds_more_but_a_smaller_share() {
        let tyre = TyreDesc::default();
        let share = |load: f32| most(&tyre, load, 1.0).1 / load;
        assert!(share(6_000.0) < share(3_000.0));
        assert!(most(&tyre, 6_000.0, 1.0).1 > most(&tyre, 3_000.0, 1.0).1);
    }

    #[test]
    fn a_lean_pushes_towards_it() {
        let tyre = TyreDesc::default();
        assert!(push(&tyre, 4_000.0, 0.0, 0.0, 0.05, 1.0).across > 100.0);
    }

    #[test]
    fn cold_soft_worn_and_wet_tyres_hold_less() {
        let tyre = TyreDesc::default();
        let road = SurfaceMaterial::default();
        let good = warm(&tyre);
        let left = |c: &Condition, wet: f32| grip_left(&tyre, c, &road, wet);
        let best = left(&good, 0.0);
        assert!(best > 0.97, "{best}");
        let worse = [
            Condition { tread: 0.0, ..good },
            Condition {
                tread: 180.0,
                ..good
            },
            Condition {
                pressure: 90.0,
                ..good
            },
            Condition { wear: 1.0, ..good },
        ];
        for condition in worse {
            assert!(left(&condition, 0.0) < best - 0.05, "{condition:?}");
        }
        assert!((left(&good, 1.0) / best - tyre.wet_grip).abs() < 1e-4);
    }

    #[test]
    fn pressure_rises_as_it_warms() {
        let tyre = TyreDesc::default();
        let cold = Condition::new(&tyre, 20.0);
        assert!((cold.pressure_now() - cold.pressure).abs() < 0.01);
        assert!(warm(&tyre).pressure_now() > cold.pressure + 25.0);
    }
}
