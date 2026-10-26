//! Phase 53c: the sleet, hail, dust and ash beds are the engine synth's renders of their graphs,
//! byte for byte, and each sounds like something: not silent, not clipped, and hail a clatter
//! rather than a wash.

use std::path::PathBuf;

use ackee_engine::weather_sounds::{BEDS, RATE, SECONDS, bed_path, render_bed, write_beds};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn the_committed_beds_are_the_synths_renders() {
    let scratch = repository().join("target/ackee-test-scratch/weather_sounds");
    let _ = std::fs::remove_dir_all(&scratch);
    write_beds(&scratch).unwrap();
    for (name, _) in BEDS {
        let made = std::fs::read(scratch.join(bed_path(name))).unwrap();
        let committed = std::fs::read(repository().join(bed_path(name)))
            .unwrap_or_else(|e| panic!("{name}: {e}; run the make_weather_sounds example"));
        assert!(
            made == committed,
            "{name}.wav is not the render of its graph: run `cargo run -p ackee_engine \
             --example make_weather_sounds`"
        );
    }
}

#[test]
fn each_bed_is_a_sound_of_its_own() {
    let mut levels = Vec::new();
    for (name, _) in BEDS {
        let samples = render_bed(name).unwrap();
        assert_eq!(samples.len(), (SECONDS * RATE as f32) as usize, "{name}");
        let peak = samples.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(
            (peak - 0.5).abs() < 1e-4,
            "{name} peaks at half scale: {peak}"
        );
        let rms = (samples.iter().map(|v| v * v).sum::<f32>() / samples.len() as f32).sqrt();
        assert!(rms > 0.02, "{name} is not silent: {rms}");
        // The seam: the last sample and the first are neighbours on the wave.
        let seam = (samples[0] - samples[samples.len() - 1]).abs();
        assert!(seam < 0.25, "{name} loops without a click: {seam}");
        // How peaky it is: a clatter has a high crest factor, a wash a low one.
        levels.push((name, peak / rms));
    }
    let crest = |name: &str| levels.iter().find(|(n, _)| *n == name).unwrap().1;
    assert!(
        crest("hail_bed") > crest("sleet_bed") && crest("hail_bed") > crest("dust_bed"),
        "hail clatters where sleet and dust wash: {levels:?}"
    );
}
