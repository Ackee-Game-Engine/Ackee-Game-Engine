//! Every water body in a world, placed: what gameplay, buoyancy and swimming ask.

use ackee_core::math::Vec3;

use crate::body::WaterBody;
use crate::buoyancy::WaterAt;
use crate::waves::Waves;

/// A body where its entity stands.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedBody {
    /// The entity's world translation.
    pub origin: Vec3,
    pub body: WaterBody,
    pub waves: Waves,
}

/// What the water is like over a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterPoint {
    /// The surface height, waves included.
    pub height: f32,
    /// The water's velocity at the surface: its flow and the waves' orbit.
    pub velocity: Vec3,
    /// Which body, by index.
    pub body: usize,
}

/// The world's water bodies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaterField {
    pub bodies: Vec<PlacedBody>,
}

impl WaterField {
    /// The same water with every body placed `delta` nearer the origin (a floating origin's
    /// rebase, Phase 55c). Waves are evaluated from each body's origin, so the sea is the same
    /// sea where it was.
    pub fn shifted(&self, delta: Vec3) -> Self {
        Self {
            bodies: self
                .bodies
                .iter()
                .map(|placed| PlacedBody {
                    origin: placed.origin - delta,
                    ..placed.clone()
                })
                .collect(),
        }
    }

    pub fn add(&mut self, origin: Vec3, body: WaterBody) {
        self.add_in_wind(origin, body, None);
    }

    /// Adds a body under a weather whose steady wind is `wind` m/s (see
    /// [`WaterBody::wave_set_in`]).
    pub fn add_in_wind(&mut self, origin: Vec3, body: WaterBody, wind: Option<f32>) {
        let waves = body.wave_set_in(wind);
        self.bodies.push(PlacedBody {
            origin,
            body,
            waves,
        });
    }

    /// The water over a world point at time `t`: the highest surface of the bodies there.
    pub fn at(&self, x: f32, z: f32, t: f64) -> Option<WaterPoint> {
        let mut best: Option<WaterPoint> = None;
        for (index, placed) in self.bodies.iter().enumerate() {
            let (lx, lz) = (x - placed.origin.x, z - placed.origin.z);
            let Some(sample) = placed.body.sample(&placed.waves, lx, lz, t) else {
                continue;
            };
            let height = sample.height + placed.origin.y;
            if best.is_some_and(|b| b.height >= height) {
                continue;
            }
            let orbit = placed.waves.velocity(lx, lz, t);
            best = Some(WaterPoint {
                height,
                velocity: Vec3::new(
                    sample.flow[0] + orbit[0],
                    orbit[1],
                    sample.flow[1] + orbit[2],
                ),
                body: index,
            });
        }
        best
    }

    /// As [`WaterField::at`], for buoyancy.
    pub fn water_at(&self, x: f32, z: f32, t: f64) -> Option<WaterAt> {
        self.at(x, z, t).map(|p| WaterAt {
            height: p.height,
            velocity: p.velocity,
        })
    }
}
