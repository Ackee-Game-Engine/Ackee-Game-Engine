//! The beds sleet, hail, dust and ash play (Phase 53c), made with the engine's own synth.
//!
//! Each is a `*.synth.ron` graph under `content/weather/sounds/`, rendered offline here into a
//! loop and written beside it as a `*.wav` that the ambience plays like any other bed
//! ([`crate::audio::AmbienceLoops::with_weather_beds`]). Nothing is downloaded: the graphs are
//! filtered noise and clicks, written for the repository, and the render is a pure function of
//! the graph and a fixed seed, so `cargo run -p ackee_engine --example make_weather_sounds`
//! writes the same bytes every time and `tests/weather_sounds.rs` holds the files to it.
//!
//! A loop is rendered twice as long as it plays and cross-faded with itself half a loop along,
//! as the seasons sample's beds are, so the end meets the start without a seam.

use std::sync::Arc;

/// Every bed is rendered and written at this rate.
pub const RATE: u32 = 44_100;
/// How long each loop is, in seconds.
pub const SECONDS: f32 = 4.0;
/// The seed the voices are rendered with. Fixed: the files are assets, not runs.
const SEED: u64 = 0x5345_4153_4f4e_5335;

/// The beds by name, with their graphs.
pub const BEDS: [(&str, &str); 4] = [
    (
        "sleet_bed",
        include_str!("../../../content/weather/sounds/sleet_bed.synth.ron"),
    ),
    (
        "hail_bed",
        include_str!("../../../content/weather/sounds/hail_bed.synth.ron"),
    ),
    (
        "dust_bed",
        include_str!("../../../content/weather/sounds/dust_bed.synth.ron"),
    ),
    (
        "ash_bed",
        include_str!("../../../content/weather/sounds/ash_bed.synth.ron"),
    ),
];

/// Where a bed's loop lives under an asset root.
pub fn bed_path(name: &str) -> String {
    format!("content/weather/sounds/{name}.wav")
}

/// Renders one bed's loop, mono, at [`RATE`], peaking at half scale.
pub fn render_bed(name: &str) -> Result<Vec<f32>, String> {
    let (_, text) = BEDS
        .iter()
        .find(|(bed, _)| *bed == name)
        .ok_or_else(|| format!("no weather bed called `{name}`"))?;
    let path = std::path::PathBuf::from(format!("content/weather/sounds/{name}.synth.ron"));
    let program = Arc::new(ackee_synth::Program::parse(text, &path, &|_| None)?);
    let count = (SECONDS * RATE as f32) as usize;
    // A second of settling first, so the filters and the clocks are under way when the loop
    // starts, then the loop and the half it is cross-faded with.
    let settle = RATE as usize;
    let rendered = ackee_synth::render(&program, RATE, SEED, settle + count, &[]);
    let raw: Vec<f32> = rendered[settle..]
        .iter()
        .map(|frame| 0.5 * (frame[0] + frame[1]))
        .collect();
    let half = count / 2;
    let looped: Vec<f32> = (0..count)
        .map(|i| {
            // At the seam the two copies swap weights, so the wave is continuous across it.
            let fade = if i < half {
                i as f32 / half as f32
            } else {
                (count - i) as f32 / half as f32
            };
            raw[i] * fade + raw[(i + half) % count] * (1.0 - fade)
        })
        .collect();
    let peak = looped.iter().fold(1e-6f32, |a, &b| a.max(b.abs()));
    Ok(looped.into_iter().map(|v| v / peak * 0.5).collect())
}

/// Renders every bed and writes it under `root` at [`bed_path`].
pub fn write_beds(root: &std::path::Path) -> Result<(), String> {
    for (name, _) in BEDS {
        let samples = render_bed(name)?;
        let path = root.join(bed_path(name));
        ackee_audio::write_wav(&path, RATE, &samples)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(())
}
