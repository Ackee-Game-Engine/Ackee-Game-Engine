//! The preset library (Phase 52h): a body's level, depth, waves and colours as a starting point
//! for each kind of water. A preset gives everything but the shape, which the author draws.

use crate::body::{Shape, WaterBody};
use crate::waves::WaveSettings;

/// The presets, by name: a calm lake, a harbour, the open ocean and a mountain stream.
pub const PRESETS: [&str; 4] = ["calm_lake", "harbour", "open_ocean", "mountain_stream"];

/// A preset's body with `shape`, or `None` for a name that is no preset.
pub fn preset(name: &str, shape: Shape) -> Option<WaterBody> {
    let waves = |wind_speed: f32, fetch: f32, choppiness: f32| {
        Some(WaveSettings {
            wind_speed,
            fetch,
            choppiness,
            ..Default::default()
        })
    };
    let (depth, shore, flow_speed, waves, absorption, scattering) = match name {
        "calm_lake" => (
            6.0,
            10.0,
            0.0,
            waves(2.5, 2_000.0, 0.3),
            [0.5, 0.12, 0.09],
            [0.02, 0.06, 0.05],
        ),
        "harbour" => (
            8.0,
            6.0,
            0.0,
            waves(6.0, 5_000.0, 0.5),
            [0.45, 0.1, 0.08],
            [0.02, 0.07, 0.07],
        ),
        "open_ocean" => (
            40.0,
            20.0,
            0.0,
            waves(10.0, 200_000.0, 0.7),
            [0.45, 0.09, 0.05],
            [0.015, 0.06, 0.09],
        ),
        "mountain_stream" => (1.2, 3.0, 2.5, None, [0.35, 0.08, 0.07], [0.03, 0.07, 0.06]),
        _ => return None,
    };
    Some(WaterBody {
        shape,
        level: 0.0,
        depth,
        shore,
        flow_speed,
        waves,
        ambience: None,
        absorption,
        scattering,
        flow_map: None,
        inflows: Vec::new(),
        dry: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_a_body() {
        for name in PRESETS {
            let body = preset(name, Shape::Ocean).unwrap();
            assert_eq!(WaterBody::parse(&body.to_ron()).unwrap(), body);
        }
        assert!(preset("lava", Shape::Ocean).is_none());
    }
}
