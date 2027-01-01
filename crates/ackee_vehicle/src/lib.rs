//! Vehicle dynamics (ABI 1.66, ADR 0167): what the `dynamics` of a vehicle's description does.
//!
//! [`solve`] takes a chassis through one step of the physics in many small ones: each wheel's hub
//! moves on its spring, its tyre meets the ground it found there and turns under the drive and the
//! brakes, and the air pushes. What comes back is the chassis's new velocity. [`wear`] then warms,
//! wears and mends what the step worked. [`line`] finds the quickest way along a route, and
//! [`driver`] follows one.
//!
//! Nothing in here knows an entity, a clock or a random number, so the same inputs give the same
//! bits, and a caller can run a vehicle that is in no world.

pub mod drive;
pub mod driver;
pub mod line;
mod solve;
pub mod tyre;
mod wear;

pub use solve::{Chassis, Controls, Ground, State, Under, WheelState, solve};
pub use wear::{impact, wear};

use ackee_core::math::Vec3;
use ackee_scene::vehicle::VehicleDesc;
use ackee_scene::vehicle_dynamics::{AxleDesc, DynamicsDesc, TyreDesc};

/// A vehicle's description with its axles sorted out.
#[derive(Debug, Clone)]
pub struct Spec<'a> {
    pub desc: &'a VehicleDesc,
    pub dynamics: &'a DynamicsDesc,
    /// By wheel; an ordinary one where the list ends.
    pub tyres: &'a [TyreDesc],
    /// Front to rear, each of one or two wheels.
    pub axles: Vec<AxleDesc>,
    /// The axle each wheel is on.
    pub axle_of: Vec<usize>,
}

impl<'a> Spec<'a> {
    pub fn new(desc: &'a VehicleDesc, dynamics: &'a DynamicsDesc, tyres: &'a [TyreDesc]) -> Self {
        let count = desc.wheels.len();
        let mut axles: Vec<AxleDesc> = Vec::new();
        let mut taken = vec![false; count];
        for axle in &dynamics.axles {
            let mut axle = axle.clone();
            axle.wheels.truncate(2);
            axle.wheels.retain(|&w| {
                let free = taken.get(w as usize) == Some(&false);
                if free {
                    taken[w as usize] = true;
                }
                free
            });
            if !axle.wheels.is_empty() {
                axles.push(axle);
            }
        }
        // The rest by where they are: two as far along as each other are an axle.
        let place = |w: usize| desc.wheels[w].position;
        for w in 0..count {
            if std::mem::replace(&mut taken[w], true) {
                continue;
            }
            let mut wheels = vec![w as u32];
            let beside =
                (w + 1..count).find(|&o| !taken[o] && (place(o)[2] - place(w)[2]).abs() < 0.05);
            if let Some(other) = beside {
                taken[other] = true;
                wheels.push(other as u32);
            }
            axles.push(AxleDesc {
                wheels,
                ..AxleDesc::default()
            });
        }
        let along = |axle: &AxleDesc| {
            let on = axle.wheels.iter().map(|&w| place(w as usize)[2]);
            on.sum::<f32>() / axle.wheels.len() as f32
        };
        for axle in &mut axles {
            (axle.wheels).sort_by(|&a, &b| place(a as usize)[0].total_cmp(&place(b as usize)[0]));
        }
        axles.sort_by(|a, b| along(a).total_cmp(&along(b)));
        let mut axle_of = vec![0; count];
        for (i, axle) in axles.iter().enumerate() {
            for &w in &axle.wheels {
                axle_of[w as usize] = i;
            }
        }
        Self {
            desc,
            dynamics,
            tyres,
            axles,
            axle_of,
        }
    }

    pub fn tyre(&self, wheel: usize) -> TyreDesc {
        self.tyres.get(wheel).copied().unwrap_or_default()
    }

    /// The way the engine turns against the wheels in a gear, final drive and all.
    pub fn ratio(&self, gear: i32) -> f32 {
        let own = match gear {
            g if g >= 1 => self.desc.gears.get(g as usize - 1).copied().unwrap_or(0.0),
            -1 => -self.desc.reverse,
            _ => 0.0,
        };
        own * self.desc.final_drive
    }

    pub fn top_gear(&self) -> i32 {
        self.desc.gears.len() as i32
    }

    /// An axle's middle, in the chassis's space.
    pub fn axle_middle(&self, axle: usize) -> Vec3 {
        let on = &self.axles[axle].wheels;
        let sum: Vec3 = (on.iter())
            .map(|&w| Vec3::from_array(self.desc.wheels[w as usize].position))
            .sum();
        sum / on.len() as f32
    }

    /// Metres between the first axle and the last.
    pub fn wheelbase(&self) -> f32 {
        match self.axles.len() {
            0 | 1 => 0.0,
            n => self.axle_middle(n - 1).z - self.axle_middle(0).z,
        }
    }
}

/// A value at `x` on a list of `(x, value)` points, held at its ends; 1 on an empty one.
pub fn curve(points: &[[f32; 2]], x: f32) -> f32 {
    let Some(first) = points.first() else {
        return 1.0;
    };
    if x <= first[0] {
        return first[1];
    }
    for pair in points.windows(2) {
        let ([x0, y0], [x1, y1]) = (pair[0], pair[1]);
        if x <= x1 {
            let share = if x1 > x0 { (x - x0) / (x1 - x0) } else { 1.0 };
            return y0 + (y1 - y0) * share;
        }
    }
    points[points.len() - 1][1]
}
