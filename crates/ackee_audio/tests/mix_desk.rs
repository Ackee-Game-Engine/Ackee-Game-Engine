//! Phase 83 through the record: shapes, curves and the air (83c), control buses and sounds on
//! the beat (83e), and the report lines they write.

use std::path::Path;

use ackee_audio::attenuation::{AirAbsorption, SourceShape, register_curve};
use ackee_audio::modulation::{LfoShape, ModRoute, ModSource, ModTarget};
use ackee_audio::{Audio, Bus, Quantize, Rolloff, Spatial};
use ackee_core::math::Vec3;

fn lines(audio: &Audio) -> Vec<String> {
    audio.event_lines(Path::new(""))
}

#[test]
fn a_shape_is_heard_from_its_surface_and_is_a_report_line() {
    let mut audio = Audio::silent();
    let spatial = Spatial {
        min_distance: 1.0,
        max_distance: 40.0,
        rolloff: Rolloff::Linear,
    };
    let point = audio.next_handle();
    audio.play_at(
        point,
        Bus::Sfx,
        "river.wav",
        Vec3::new(0.0, 0.0, -20.0),
        1.0,
        spatial,
        true,
    );
    let river = audio.next_handle();
    audio.play_at(
        river,
        Bus::Sfx,
        "river.wav",
        Vec3::new(0.0, 0.0, -20.0),
        1.0,
        spatial,
        true,
    );
    audio.set_shape(river, SourceShape::Sphere { radius: 10.0 });
    let far = audio.spatial_mix(point).unwrap().gain;
    let near = audio.spatial_mix(river).unwrap().gain;
    // Ten metres from the sphere's surface, against twenty from the point.
    assert!((far - spatial.attenuation(20.0)).abs() < 1e-6);
    assert!((near - spatial.attenuation(10.0)).abs() < 1e-6);
    assert!(lines(&audio).contains(&format!("spatial {river} shape sphere 10")));
    // Inside it, whole and in the middle.
    audio.set_listener(ackee_audio::Listener {
        position: Vec3::new(0.0, 0.0, -15.0),
        ..Default::default()
    });
    let inside = audio.spatial_mix(river).unwrap();
    assert_eq!((inside.gain, inside.pan), (1.0, 0.0));
}

#[test]
fn a_curve_and_the_logarithmic_law_shape_the_fall() {
    let curve =
        register_curve("mix_desk_test_shelf", &[(0.0, 1.0), (0.5, 1.0), (1.0, 0.0)]).unwrap();
    let spatial = Spatial {
        min_distance: 0.0,
        max_distance: 100.0,
        rolloff: Rolloff::Curve(curve),
    };
    assert!((spatial.attenuation(40.0) - 1.0).abs() < 1e-6);
    assert!((spatial.attenuation(75.0) - 0.5).abs() < 1e-3);
    assert_eq!(
        Rolloff::from_index(Rolloff::Curve(curve).index()),
        Rolloff::Curve(curve)
    );
    let log = Spatial {
        min_distance: 1.0,
        max_distance: 101.0,
        rolloff: Rolloff::Logarithmic,
    };
    // Half way, half of -60 dB.
    let half = 20.0 * log.attenuation(51.0).log10();
    assert!((half + 30.0).abs() < 1e-3, "{half}");
    assert_eq!(log.attenuation(101.0), 0.0);
    // The report names the curve.
    let mut audio = Audio::silent();
    let h = audio.next_handle();
    audio.play_at(h, Bus::Sfx, "a.wav", Vec3::ZERO, 1.0, spatial, false);
    assert!(
        lines(&audio)[0].ends_with("curve:mix_desk_test_shelf"),
        "{:?}",
        lines(&audio)
    );
}

#[test]
fn the_air_low_passes_far_sounds_in_the_record() {
    let mut audio = Audio::silent();
    let spatial = Spatial {
        max_distance: 2_000.0,
        ..Spatial::default()
    };
    let h = audio.next_handle();
    audio.play_at(
        h,
        Bus::Sfx,
        "horn.wav",
        Vec3::new(0.0, 0.0, -500.0),
        1.0,
        spatial,
        true,
    );
    assert_eq!(audio.spatial_mix(h).unwrap().air_low_pass, 20_000.0);
    audio.set_air_absorption(AirAbsorption { scale: 1.0 });
    let air = audio.spatial_mix(h).unwrap().air_low_pass;
    assert!((1_900.0..2_000.0).contains(&air), "{air}");
    // Not a report line: a project's setting.
    assert_eq!(lines(&audio).len(), 1);
}

#[test]
fn the_hrtf_changes_nothing_the_record_reports() {
    let run = |hrtf: bool| {
        let mut audio = Audio::silent();
        audio.set_hrtf(hrtf);
        let h = audio.next_handle();
        audio.play_at(
            h,
            Bus::Sfx,
            "step.wav",
            Vec3::new(3.0, 0.0, -2.0),
            1.0,
            Spatial::default(),
            false,
        );
        (lines(&audio), audio.spatial_mix(h).unwrap())
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn a_control_bus_moves_a_bus_on_the_fixed_tick() {
    let mut audio = Audio::silent();
    audio.define_control(
        "breath",
        ModSource::Lfo {
            shape: LfoShape::Sine,
            rate: 1.0,
            depth: 0.5,
            offset: 0.5,
            phase: 0.0,
            seed: 0,
        },
        vec![ModRoute {
            target: ModTarget::BusVolume(Bus::Ambience),
            from: 0.0,
            to: 1.0,
        }],
    );
    assert!((audio.bus_mix(Bus::Ambience).volume - 0.5).abs() < 1e-6);
    for _ in 0..15 {
        audio.tick_modulation(1.0 / 60.0);
    }
    assert!((audio.bus_mix(Bus::Ambience).volume - 1.0).abs() < 1e-5);
    for _ in 0..30 {
        audio.tick_modulation(1.0 / 60.0);
    }
    assert!(audio.bus_mix(Bus::Ambience).volume < 1e-5);
    // The mix moving is not a line; gameplay's gates and sets are.
    assert!(lines(&audio).is_empty());
    audio.define_control("wind", ModSource::Value { initial: 0.0 }, Vec::new());
    audio.set_frame(9);
    assert!(audio.control_set("wind", 0.75));
    assert!(!audio.control_set("nothing", 1.0));
    assert!(audio.control_gate("wind", true));
    assert_eq!(
        lines(&audio),
        [
            "control wind set 0.75 frame 9",
            "control wind gate on frame 9"
        ]
    );
}

#[test]
fn a_sound_on_the_beat_is_a_report_line_with_its_frame() {
    let mut audio = Audio::silent();
    audio.set_frame(120);
    let h = audio.play_quantized(Bus::Sfx, "sounds/hit.wav", 0.8, Quantize::Bar);
    assert_eq!(
        lines(&audio),
        [format!(
            "quantized {h} sfx sounds/hit.wav 0.8 bar frame 120"
        )]
    );
    // The debugger lists it among the one-shots.
    let view = audio.debug_view();
    assert_eq!(view.one_shots[0].3, 120);
}

#[test]
fn a_bus_convolution_is_a_report_line_and_the_record_stays_the_same_without_a_device() {
    let mut audio = Audio::silent();
    let room = ackee_audio::convolution::ImpulseResponse::generated(48_000, 0.5, 3);
    audio.set_bus_convolution(Bus::Sfx, Some(("generated 0.5", &room)), 0.3);
    audio.set_bus_convolution(Bus::Sfx, None, 0.0);
    assert_eq!(
        lines(&audio),
        [
            "bus sfx convolution generated 0.5 0.3",
            "bus sfx convolution off"
        ]
    );
}

#[test]
fn a_cooked_stream_is_primed_with_what_its_cook_wrote_and_plays_through() {
    use kira::backend::mock::{MockBackend, MockBackendSettings};
    use kira::sound::PlaybackState;
    use kira::{AudioManager, AudioManagerSettings};

    let rate = 48_000u32;
    let samples: Vec<f32> = (0..rate * 3)
        .flat_map(|i| {
            let x = (i as f32 * 0.03).sin() * 0.4;
            [x, -x]
        })
        .collect();
    let encoded = ackee_audio::encode::encode_vorbis(
        &samples,
        2,
        rate,
        &ackee_audio::encode::EncodeSettings::default(),
    )
    .unwrap();
    assert!(encoded.prime_bytes > 0 && (encoded.prime_bytes as usize) < encoded.bytes.len());
    let dir = std::env::temp_dir().join(format!("ackee_audio_prime_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("theme.ogg");
    std::fs::write(&path, &encoded.bytes).unwrap();
    assert_eq!(
        ackee_audio::prime_stream(&path).unwrap(),
        encoded.prime_bytes as usize
    );
    // Primed or not, it plays to its end.
    let mut manager = AudioManager::<MockBackend>::new(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: rate },
        internal_buffer_size: 4_096,
        ..Default::default()
    })
    .unwrap();
    let handle = manager
        .play(ackee_audio::open_streaming(&path).unwrap())
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut ended = false;
    while std::time::Instant::now() < deadline {
        manager.backend_mut().on_start_processing();
        manager.backend_mut().process();
        if handle.state() == PlaybackState::Stopped {
            ended = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(ended);
    ackee_audio::unprime_stream(&path);
    let _ = std::fs::remove_file(&path);
}
