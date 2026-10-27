//! Generates the sounds of `samples/blaster_assets` (the 2D sample).
//!
//! cargo run -p ackee_engine --example make_blaster_assets
//!
//! Since Phase 71 its sprites are not drawn here: the ship, the asteroids, the laser, the
//! explosion and smoke, the pickup and the nebula are modelled, lit and rendered in Blender by
//! `tools/blender_art/blaster` (its README says how to make them again).

use std::f32::consts::TAU;
use std::path::PathBuf;

const RATE: u32 = 44_100;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/blaster_assets");

    let laser = sweep(1400.0, 380.0, 0.12, 0.28, true);
    let explode = noise_burst(0.45, 0.55);
    let hit = sweep(300.0, 60.0, 0.35, 0.5, true)
        .into_iter()
        .zip(noise_burst(0.35, 0.3))
        .map(|(a, b)| a + b)
        .collect::<Vec<_>>();
    let start = [440.0, 660.0, 880.0]
        .iter()
        .flat_map(|&f| sweep(f, f, 0.09, 0.35, false))
        .collect::<Vec<_>>();
    for (name, samples) in [
        ("laser", laser),
        ("explode", explode),
        ("hit", hit),
        ("start", start),
    ] {
        let path = root.join(format!("sounds/{name}.wav"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        ackee_engine::audio::write_wav(&path, RATE, &samples).unwrap();
        println!("wrote {}", path.display());
    }
}

/// A frequency sweep; `square` gives a retro buzz instead of a sine.
fn sweep(from_hz: f32, to_hz: f32, seconds: f32, gain: f32, square: bool) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut phase = 0.0f32;
    (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            phase += TAU * (from_hz + (to_hz - from_hz) * t) / RATE as f32;
            let wave = if square {
                phase.sin().signum() * 0.6
            } else {
                phase.sin()
            };
            wave * (t * 60.0).min(1.0) * (1.0 - t) * gain
        })
        .collect()
}

/// Filtered noise with a fast attack and slow decay.
fn noise_burst(seconds: f32, gain: f32) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut state = 987_654_321u32;
    let mut smooth = 0.0f32;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let white = state as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let t = i as f32 / count as f32;
            // Low-pass that closes over time: a rumble after the crack.
            smooth += (white - smooth) * (0.6 - 0.5 * t);
            smooth * (t * 200.0).min(1.0) * (1.0 - t).powi(2) * gain
        })
        .collect()
}
