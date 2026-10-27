//! Phase 83 ("Mix Desk") in a headless run: the cook's encoding and loudness (83b), the
//! project's space and control buses (83c, 83e), middleware kept out of the report (83d) and the
//! debugger's timeline (83a).

use std::path::PathBuf;

use ackee_engine::audio::{Audio, Bus, Quantize, write_wav};
use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::{App, Simulation};

/// A fresh asset directory with a scene and a one-second 1 kHz tone at -20 dBFS (mono, 48 kHz):
/// -23.0 LUFS by BS.1770 (a mono sine's mean square is half its peak's square, and the
/// K-weighting's +0.69 dB at 1 kHz cancels the formula's -0.691).
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/mix_desk")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    let tone: Vec<f32> = (0..48_000 * 3)
        .map(|i| 0.1 * (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin())
        .collect();
    write_wav(&dir.join("sounds/tone.wav"), 48_000, &tone).unwrap();
    dir
}

fn run(name: &str) -> Simulation {
    let dir = assets(name);
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().expect("the scene starts")
}

fn cook(
    dir: &std::path::Path,
    pack: &std::path::Path,
    encode: bool,
) -> ackee_engine::cook::CookReport {
    ackee_engine::cook::cook_to_file(
        &ackee_engine::cook::CookOptions {
            root: dir.to_path_buf(),
            cache: None,
            audio_encode: encode.then(ackee_engine::audio::encode::EncodeSettings::default),
            ..Default::default()
        },
        pack,
    )
    .unwrap()
}

/// 83b: `[audio.cook]` encodes the WAV to Ogg Vorbis under its own name, the same bytes every
/// cook; its loudness reads -23.0 LUFS within 0.1 LU, in the report and in the file; and the
/// pack's sound decodes to the source's length.
#[test]
fn the_cook_encodes_measures_and_gives_the_same_bytes_twice() {
    let dir = assets("cook_encode");
    let first = dir.with_file_name("cook_encode_1.ackpak");
    let second = dir.with_file_name("cook_encode_2.ackpak");
    let report = cook(&dir, &first, true);
    cook(&dir, &second, true);
    assert_eq!(
        std::fs::read(&first).unwrap(),
        std::fs::read(&second).unwrap(),
        "two cooks, the same bytes"
    );
    let pack = ackee_engine::vfs::Pack::open(&first).unwrap();
    let entry = pack.entry("sounds/tone.wav").unwrap();
    assert!(!entry.is_compressed(), "an Ogg is stored as it is");
    let bytes = pack.read("sounds/tone.wav").unwrap().unwrap();
    assert!(bytes.starts_with(b"OggS"), "encoded to Ogg");
    assert_eq!(report.loudness.len(), 1);
    let measured = report.loudness[0].lufs.unwrap();
    assert!((measured + 23.0).abs() < 0.1, "{measured} LUFS");
    let comment: f64 = ackee_engine::audio::encode::vorbis_comment(&bytes, "ACKEE_LUFS")
        .unwrap()
        .parse()
        .unwrap();
    assert!((comment - measured).abs() < 0.01);
    let (channels, rate, samples) = ackee_engine::audio::encode::decode_source(&bytes).unwrap();
    assert_eq!((channels, rate, samples.len()), (1, 48_000, 48_000 * 3));

    // Without `[audio.cook]` the sound ships as authored.
    let plain = dir.with_file_name("cook_plain.ackpak");
    let report = cook(&dir, &plain, false);
    assert!(report.loudness.is_empty());
    let pack = ackee_engine::vfs::Pack::open(&plain).unwrap();
    assert!(
        pack.read("sounds/tone.wav")
            .unwrap()
            .unwrap()
            .starts_with(b"RIFF")
    );
}

const MIX_DESK: &str = r#"
air_absorption = 1.0

[[attenuation]]
name = "mix_desk_engine_test"
points = [[0.0, 1.0], [0.5, 0.25], [1.0, 0.0]]

[[convolution]]
bus = "sfx"
seconds = 0.5
mix = 0.3

[[control]]
name = "gusts"
source = "lfo"
shape = "square"
rate = 1.0
depth = 0.5
offset = 0.5

[[control.route]]
target = "ambience.volume"
from = 0.25
to = 1.0

[[control]]
name = "swell"
source = "envelope"
attack = 0.5
sustain = 1.0
depth = 1.0
offset = 0.0

[middleware]
backend = "fmod"
banks = "banks"
"#;

/// 83c, 83d, 83e from `ackee.toml`: a room on the effects bus (a report line), a curve
/// registered, control buses that move the ambience bus on the fixed tick, gated by gameplay
/// (report lines with their frames), and FMOD falling back to the null backend, whose events
/// are nowhere in the report.
#[test]
fn the_project_s_space_controls_and_middleware_are_configured() {
    let mut sim = run("configure");
    let section: ackee_project::AudioSection = toml::from_str(MIX_DESK).unwrap();
    ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap();
    assert!(ackee_engine::audio::attenuation::curve_named("mix_desk_engine_test").is_some());
    // The square LFO is high for the first half second: the ambience bus at full.
    sim.step().unwrap();
    let volume = |sim: &Simulation| {
        sim.world()
            .resource::<Audio>()
            .unwrap()
            .bus_mix(Bus::Ambience)
            .volume
    };
    assert_eq!(volume(&sim), 1.0);
    for _ in 0..40 {
        sim.step().unwrap();
    }
    assert_eq!(volume(&sim), 0.25, "the low half of the square");
    assert!(ackee_engine::mix_desk::control_gate(
        sim.world_mut(),
        "swell",
        true
    ));
    for _ in 0..15 {
        sim.step().unwrap();
    }
    let swell = ackee_engine::mix_desk::control_value(sim.world(), "swell").unwrap();
    assert!(
        (swell - 0.5).abs() < 0.05,
        "a quarter-second into a half-second attack: {swell}"
    );

    let before = GameReport::capture(sim.world()).to_json();
    let middleware = sim
        .world()
        .resource::<ackee_engine::mix_desk::AudioMiddleware>()
        .unwrap();
    assert_eq!(
        middleware.0.name(),
        "none",
        "no shim here: the null backend"
    );
    assert!(middleware.0.unavailable().unwrap().contains("FMOD_SDK"));
    let id = ackee_engine::mix_desk::middleware_post(sim.world_mut(), "event:/Ambience/Wind", 0);
    ackee_engine::mix_desk::middleware_parameter(sim.world_mut(), "Wind", 0.7, 0);
    assert_ne!(id, 0);
    assert_eq!(
        GameReport::capture(sim.world()).to_json(),
        before,
        "middleware is kept out of the report"
    );

    let sounds = GameReport::capture(sim.world()).sounds;
    assert!(
        sounds.contains(&"bus sfx convolution generated 0.5 0.3".to_owned()),
        "{sounds:?}"
    );
    assert!(
        sounds
            .iter()
            .any(|line| line.starts_with("control swell gate on frame ")),
        "{sounds:?}"
    );
}

/// 83e: a sound asked for on the beat is a report line naming its frame; 83a: the debugger's
/// timeline, recorded over the run, says when it was asked for.
#[test]
fn a_quantized_sound_is_reported_and_the_timeline_scrubs_back() {
    let mut sim = run("quantized");
    ackee_engine::mix_desk::set_recording(sim.world_mut(), true);
    for _ in 0..5 {
        sim.step().unwrap();
    }
    let early = ackee_engine::mix_desk::debug_view(sim.world_mut(), None)
        .unwrap()
        .frame;
    let handle = ackee_engine::mix_desk::play_quantized(
        sim.world_mut(),
        Bus::Sfx,
        "sounds/tone.wav",
        0.9,
        Quantize::Beat,
    )
    .unwrap();
    let loop_handle =
        ackee_engine::audio::play_loop_on(sim.world_mut(), Bus::Ambience, "sounds/tone.wav", 0.4);
    for _ in 0..5 {
        sim.step().unwrap();
    }
    let sounds = GameReport::capture(sim.world()).sounds;
    assert!(
        sounds.iter().any(|line| line.starts_with(&format!(
            "quantized {handle} sfx sounds/tone.wav 0.9 beat frame "
        ))),
        "{sounds:?}"
    );
    // Live, the loop plays; at the early frame it had not started.
    let now = ackee_engine::mix_desk::why_silent(sim.world_mut(), &loop_handle.0.to_string(), None)
        .unwrap();
    assert!(now.voice.is_some());
    let then = ackee_engine::mix_desk::why_silent(
        sim.world_mut(),
        &loop_handle.0.to_string(),
        Some(early),
    )
    .unwrap();
    assert_eq!(then.reasons[0], ackee_engine::audio::Silence::NotPlaying);
}
