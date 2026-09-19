//! Generates the binary assets of `samples/demo_assets`: a grid texture, three sounds and
//! the animated robot model (also copied to `samples/ragdoll_playground_assets` and
//! `samples/terrain_assets`, and with the pickup sound to `samples/net_arena_assets`).
//!
//! cargo run -p ackee_engine --example make_demo_assets

mod robot;

use std::f32::consts::TAU;
use std::path::PathBuf;

const RATE: u32 = 44_100;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/demo_assets");

    // Soft grid for the floor: light tiles with thin darker lines.
    let size = 256u32;
    let image = image::RgbaImage::from_fn(size, size, |x, y| {
        let line = x % 64 < 2 || y % 64 < 2;
        let minor = x % 16 == 0 || y % 16 == 0;
        let c = if line {
            [92, 110, 96]
        } else if minor {
            [150, 168, 150]
        } else {
            [178, 196, 176]
        };
        image::Rgba([c[0], c[1], c[2], 255])
    });
    let texture = root.join("textures/grid.png");
    std::fs::create_dir_all(texture.parent().unwrap()).unwrap();
    image.save(&texture).unwrap();

    // Pickup: two quick rising notes.
    let pickup = [(880.0, 0.08), (1320.0, 0.14)]
        .iter()
        .flat_map(|&(freq, secs)| tone(freq, freq, secs, 0.5))
        .collect::<Vec<_>>();
    // Jump: a short upward sweep.
    let jump = tone(220.0, 520.0, 0.16, 0.4);
    // Win: a major arpeggio.
    let win = [523.25, 659.25, 783.99, 1046.5]
        .iter()
        .flat_map(|&freq| tone(freq, freq, 0.15, 0.45))
        .collect::<Vec<_>>();

    for (name, samples) in [("pickup", &pickup), ("jump", &jump), ("win", &win)] {
        let path = root.join(format!("sounds/{name}.wav"));
        ackee_engine::audio::write_wav(&path, RATE, samples).unwrap();
        println!("wrote {}", path.display());
    }
    let arena_pickup = root.join("../net_arena_assets/sounds/pickup.wav");
    std::fs::create_dir_all(arena_pickup.parent().unwrap()).unwrap();
    ackee_engine::audio::write_wav(&arena_pickup, RATE, &pickup).unwrap();
    println!("wrote {}", arena_pickup.display());
    println!("wrote {}", texture.display());

    let gltf = robot::gltf();
    for assets in [
        "demo_assets",
        "ragdoll_playground_assets",
        "net_arena_assets",
        "terrain_assets",
        "villa_assets",
    ] {
        let model = root.join("..").join(assets).join("models/robot.gltf");
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(&model, &gltf).unwrap();
        println!("wrote {}", model.display());
    }
}

/// A sine sweep with a quick attack and exponential decay.
fn tone(from_hz: f32, to_hz: f32, seconds: f32, gain: f32) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut phase = 0.0f32;
    (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            let freq = from_hz + (to_hz - from_hz) * t;
            phase += TAU * freq / RATE as f32;
            let envelope = (t * 40.0).min(1.0) * (-4.0 * t).exp();
            phase.sin() * envelope * gain
        })
        .collect()
}
