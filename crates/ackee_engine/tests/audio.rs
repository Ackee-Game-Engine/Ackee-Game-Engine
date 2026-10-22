//! Loops, delays and ambience in a real headless run.
//!
//! No device and no GPU: the game plugin inserts a silent [`Audio`], which records everything
//! and plays nothing, so what these tests read is exactly what a report on a machine with
//! speakers would hold.

use std::path::{Path, PathBuf};

use ackee_engine::audio::{Ambience, AmbienceLayer, Audio, Bus, write_wav};
use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::{App, Simulation};

/// A fresh asset directory with a scene, a save folder and a one-second tone to play.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/audio")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    let samples: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    for sound in ["thunder.wav", "rain.wav", "wind.wav"] {
        write_wav(&dir.join("sounds").join(sound), 44_100, &samples).unwrap();
    }
    dir
}

/// The scene above, started and handed back to be stepped a frame at a time (one fixed tick a
/// frame, at a sixtieth).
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

fn played(sim: &Simulation) -> usize {
    sim.world().resource::<Audio>().unwrap().played().len()
}

/// A loop started in a stepped run reaches the report, with everything done to it after.
#[test]
fn a_loop_and_its_volume_changes_are_in_the_report() {
    let mut sim = run("loop_in_the_report");
    let rain =
        ackee_engine::audio::play_loop_on(sim.world_mut(), Bus::Ambience, "sounds/rain.wav", 0.5);
    sim.step().unwrap();
    ackee_engine::audio::set_volume(sim.world_mut(), rain, 0.8);
    sim.step().unwrap();
    ackee_engine::audio::fade_to(sim.world_mut(), rain, 0.2, 2.0);
    ackee_engine::audio::set_bus_volume(sim.world_mut(), Bus::Ambience, 0.6);
    sim.step().unwrap();
    ackee_engine::audio::stop(sim.world_mut(), rain, 0.0);
    sim.step().unwrap();

    let report = GameReport::capture(sim.world());
    assert_eq!(
        report.sounds,
        [
            "loop 1 start ambience sounds/rain.wav 0.5",
            "loop 1 volume 0.8",
            "loop 1 fade 0.2 2",
            "bus ambience 0.6",
            "loop 1 stop",
        ]
    );
    assert!(
        report.to_json().contains("\"loop 1 start ambience"),
        "the lines reach the JSON parity compares:\n{}",
        report.to_json()
    );
}

/// A run that only fires one-shots writes exactly what it wrote before loops existed.
#[test]
fn a_run_without_loops_reports_what_it_always_did() {
    let mut sim = run("no_loops");
    sim.world_mut()
        .resource_mut::<Audio>()
        .unwrap()
        .play(Path::new("sounds/thunder.wav"), 1.0);
    sim.step().unwrap();
    let report = GameReport::capture(sim.world());
    assert_eq!(report.sounds, ["sounds/thunder.wav"]);
}

/// Thunder from a strike a kilometre away: 1000 / 343 is 2.915 s, which at a sixtieth is tick
/// 175. It must arrive on that tick and not a frame either side of it.
#[test]
fn thunder_a_kilometre_away_arrives_after_three_seconds() {
    let mut sim = run("thunder");
    ackee_engine::audio::play_thunder(sim.world_mut(), "sounds/thunder.wav", 1.0, 1000.0);
    let mut heard = None;
    for frame in 1..=200 {
        sim.step().unwrap();
        if heard.is_none() && played(&sim) > 0 {
            heard = Some(frame);
        }
    }
    let heard = heard.expect("the thunder was played");
    assert!(
        (174..=176).contains(&heard),
        "thunder landed on tick {heard}, not 175"
    );
    assert_eq!(played(&sim), 1, "and it was played once");
    let report = GameReport::capture(sim.world());
    assert_eq!(report.sounds, ["sounds/thunder.wav"]);
}

/// The ambience beds follow their inputs: up starts them, down stops them, and every step is
/// in the report, so a storm replays.
#[test]
fn ambience_beds_start_and_stop_with_their_inputs() {
    let mut sim = run("ambience");
    {
        let ambience = sim.world_mut().resource_mut::<Ambience>().unwrap();
        ambience.loops.rain = Some("sounds/rain.wav".into());
        ambience.loops.wind = Some("sounds/wind.wav".into());
    }
    sim.step().unwrap();
    assert!(
        sim.world()
            .resource::<Ambience>()
            .unwrap()
            .handle(AmbienceLayer::Rain)
            .is_none(),
        "a still, dry scene plays nothing"
    );

    // The storm comes up.
    {
        let ambience = sim.world_mut().resource_mut::<Ambience>().unwrap();
        ambience.inputs.rain = 0.7;
        ambience.inputs.wind = 0.4;
    }
    sim.step().unwrap();
    let ambience = sim.world().resource::<Ambience>().unwrap();
    assert!(ambience.handle(AmbienceLayer::Wind).is_some());
    assert!(ambience.handle(AmbienceLayer::Rain).is_some());
    assert!(ambience.handle(AmbienceLayer::Snow).is_none(), "no snow");

    // And blows over.
    {
        let ambience = sim.world_mut().resource_mut::<Ambience>().unwrap();
        ambience.inputs.rain = 0.0;
        ambience.inputs.wind = 0.0;
    }
    sim.step().unwrap();
    assert!(
        sim.world()
            .resource::<Ambience>()
            .unwrap()
            .handle(AmbienceLayer::Rain)
            .is_none()
    );

    let report = GameReport::capture(sim.world());
    assert_eq!(
        report.sounds,
        [
            "loop 1 start ambience sounds/wind.wav 0.4",
            "loop 2 start ambience sounds/rain.wav 0.7",
            "loop 1 stop 1.5",
            "loop 2 stop 1.5",
        ]
    );
}

/// Phase 39b: a bus volume gameplay sets (an options menu's slider) is kept in the player's
/// settings and set again when the game next starts.
#[test]
fn bus_volumes_survive_a_restart() {
    let start = |dir: &Path| {
        let mut app = App::new();
        app.add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.to_path_buf(),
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
    };
    let dir = assets("bus_volumes_restart");
    let mut sim = start(&dir);
    assert_eq!(
        ackee_engine::audio::bus_volume(sim.world(), Bus::Music),
        1.0
    );
    ackee_engine::audio::set_bus_volume(sim.world_mut(), Bus::Music, 0.3);
    ackee_engine::audio::set_bus_volume(sim.world_mut(), Bus::Sfx, 0.75);
    sim.step().unwrap();
    assert_eq!(
        ackee_engine::audio::bus_volume(sim.world(), Bus::Music),
        0.3
    );
    drop(sim);

    let sim = start(&dir);
    let audio = sim.world().resource::<Audio>().unwrap();
    assert_eq!(audio.bus_volume(Bus::Music), 0.3);
    assert_eq!(audio.bus_volume(Bus::Sfx), 0.75);
    assert_eq!(audio.bus_volume(Bus::Ambience), 1.0);
    assert_eq!(ackee_engine::audio::bus_volume(sim.world(), Bus::Sfx), 0.75);
}

/// A project's mix (Phase 40a): its own bus is there to play on, and a snapshot asked for
/// before a frame and blended in over a second is all the way in at the end of the sixtieth
/// frame, the one that frame's sixtieth of a second completes.
#[test]
fn a_snapshot_from_gameplay_arrives_on_the_sixtieth_frame() {
    let mut sim = run("snapshot_frames");
    let section: ackee_project::AudioSection = toml::from_str(
        r#"
[[bus]]
name = "dialogue"

[[duck]]
bus = "music"
by = "dialogue"

[snapshots.underwater]
sfx = { volume = 0.5, low_pass = 600 }
"#,
    )
    .unwrap();
    ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap();
    let dialogue = Bus::parse("dialogue").unwrap();
    ackee_engine::audio::play_on(sim.world_mut(), dialogue, "sounds/thunder.wav", 1.0);
    assert!(!ackee_engine::audio::blend_snapshot(
        sim.world_mut(),
        "pause",
        1.0,
        0.0
    ));
    assert!(ackee_engine::audio::blend_snapshot(
        sim.world_mut(),
        "underwater",
        1.0,
        1.0
    ));
    for frame in 1..=60 {
        sim.step().unwrap();
        let audio = sim.world().resource::<Audio>().unwrap();
        let mix = audio.bus_mix(Bus::Sfx);
        if frame < 60 {
            assert!(mix.filter.low_pass > 600.0, "frame {frame}");
        } else {
            assert_eq!(mix.filter.low_pass, 600.0);
            assert_eq!(mix.volume, 0.5);
        }
    }
    assert_eq!(
        GameReport::capture(sim.world()).sounds,
        [
            // Every one-shot as reports have always listed it, then which bus it went to.
            "sounds/thunder.wav",
            "sound dialogue sounds/thunder.wav 1",
            "snapshot underwater 1 1",
            // Dialogue ducks the music (the default 12 dB, from -40 dBFS): the record follows
            // it from the frame the line is heard to the frame it ends, a second later.
            "duck music -12 frame 1",
            "duck music 0 frame 60"
        ]
    );
}

/// A section that names a parent bus nobody defined is refused, and says which.
#[test]
fn a_mix_with_a_missing_parent_is_refused() {
    let mut sim = run("mix_missing_parent");
    let section: ackee_project::AudioSection =
        toml::from_str("[[bus]]\nname = \"radio\"\nparent = \"voices\"\n").unwrap();
    let error = ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap_err();
    assert!(error.contains("voices"), "{error}");
}

/// A sound on an entity driven past the camera (Phase 40c): higher in pitch coming, lower
/// going, by the ratio the speed of sound says.
#[test]
fn a_car_passing_the_camera_rises_then_falls_in_pitch() {
    use ackee_engine::audio::Spatial;
    use ackee_engine::core::math::Vec3;
    use ackee_scene::Transform;
    let mut sim = run("doppler_pass");
    let speed = 30.0f32;
    let start = Vec3::new(-300.0, 0.0, -3.0);
    let car = sim
        .world_mut()
        .spawn_bundle(Transform::from_translation(start));
    let engine = ackee_engine::audio::play_at(
        sim.world_mut(),
        Bus::Sfx,
        "sounds/wind.wav",
        start,
        1.0,
        Spatial {
            min_distance: 1.0,
            max_distance: 1000.0,
            ..Spatial::default()
        },
        true,
    );
    ackee_engine::audio::attach(sim.world_mut(), engine, car);
    let mut pitches = Vec::new();
    for frame in 1..=1200 {
        let x = start.x + speed * frame as f32 / 60.0;
        sim.world_mut()
            .get_mut::<Transform>(car)
            .unwrap()
            .translation = Vec3::new(x, 0.0, -3.0);
        sim.step().unwrap();
        let mix = sim
            .world()
            .resource::<Audio>()
            .unwrap()
            .spatial_mix(engine)
            .unwrap();
        pitches.push((x, mix.pitch));
    }
    let coming = pitches.iter().find(|(x, _)| *x > -200.0).unwrap().1;
    let going = pitches.iter().find(|(x, _)| *x > 200.0).unwrap().1;
    let c = 343.0f32;
    assert!((coming - c / (c - speed)).abs() < 2e-3, "{coming}");
    assert!((going - c / (c + speed)).abs() < 2e-3, "{going}");
    // It falls through 1 as it passes, and never rises again.
    let mut last = f32::INFINITY;
    for (x, pitch) in &pitches[1..] {
        assert!(*pitch <= last + 1e-4, "at {x}: {pitch} after {last}");
        last = *pitch;
    }
}

/// A footsteps container (Phase 40d): its choices are the same run after run, past its voice
/// limit the oldest goes virtual, and voices end by the clock with no device.
#[test]
fn a_container_chooses_by_the_seed_and_keeps_to_its_limit() {
    let lines = || {
        let mut sim = run("container_steps");
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/audio/container_steps");
        std::fs::write(
            dir.join("steps.sound.ron"),
            r#"(
                variations: [(path: "sounds/thunder.wav"), (path: "sounds/rain.wav"), (path: "sounds/wind.wav")],
                avoid_repeat: true,
                volume: (0.5, 1.0),
                pitch: (0.9, 1.1),
                voice_limit: 2,
            )"#,
        )
        .unwrap();
        let mut handles = Vec::new();
        for _ in 0..3 {
            handles.push(ackee_engine::audio::play_container(
                sim.world_mut(),
                "steps.sound.ron",
                1.0,
            ));
            sim.step().unwrap();
        }
        let audio = sim.world().resource::<Audio>().unwrap();
        assert_eq!(
            audio.voice_is_real(handles[0]),
            Some(false),
            "past the limit of two"
        );
        assert_eq!(audio.voice_is_real(handles[2]), Some(true));
        // The tone is a second long: two seconds later every voice has ended.
        for _ in 0..150 {
            sim.step().unwrap();
        }
        let audio = sim.world().resource::<Audio>().unwrap();
        assert!(handles.iter().all(|h| !audio.is_playing(*h)));
        GameReport::capture(sim.world()).sounds
    };
    let first = lines();
    assert_eq!(first, lines(), "the same seed, the same voices");
    assert_eq!(first.len(), 5, "{first:?}");
    assert!(
        first[0].starts_with("container 1 steps.sound.ron sfx sounds/"),
        "{first:?}"
    );
    assert_eq!(first[3], "voice 1 virtual");
    // The first voice is pitched below the second, so it outlasts it: when the second ends
    // it is the oldest voice still playing and takes the freed slot back.
    assert!(first[4].starts_with("voice 1 real "), "{first:?}");
    let files: Vec<&str> = first[..3]
        .iter()
        .map(|line| line.split(' ').nth(4).unwrap())
        .collect();
    assert!(
        files.windows(2).all(|w| w[0] != w[1]),
        "avoid_repeat: {files:?}"
    );
}

/// Music from gameplay (Phase 40e): a track, a transition on the bar, a stinger on the beat
/// and the intensity reach the report in the order asked; the timing itself is the audio
/// crate's, tested to the sample there.
#[test]
fn music_requests_reach_the_report() {
    use ackee_engine::audio::Quantize;
    let mut sim = run("music_lines");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/audio/music_lines");
    std::fs::write(
        dir.join("explore.music.ron"),
        r#"(bpm: 100.0, stems: [(path: "sounds/rain.wav"), (path: "sounds/wind.wav", fade: Some((0.5, 0.9)))])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("combat.music.ron"),
        r#"(bpm: 140.0, beats_per_bar: 3, stems: [(path: "sounds/thunder.wav")])"#,
    )
    .unwrap();
    ackee_engine::audio::music_play(sim.world_mut(), "explore.music.ron", Quantize::Now, 0.0);
    sim.step().unwrap();
    ackee_engine::audio::music_intensity(sim.world_mut(), 0.7, 2.0);
    ackee_engine::audio::music_play(sim.world_mut(), "combat.music.ron", Quantize::Bar, 1.5);
    ackee_engine::audio::music_stinger(sim.world_mut(), "sounds/thunder.wav", Quantize::Beat, 0.8);
    ackee_engine::audio::music_play(sim.world_mut(), "missing.music.ron", Quantize::Bar, 1.0);
    sim.step().unwrap();
    let audio = sim.world().resource::<Audio>().unwrap();
    assert_eq!(audio.music_track(), Some("combat.music.ron"));
    assert_eq!(audio.music_intensity_target(), 0.7);
    assert_eq!(
        GameReport::capture(sim.world()).sounds,
        [
            "music play explore.music.ron now 0",
            "music intensity 0.7 2",
            "music play combat.music.ron bar 1.5",
            "music stinger sounds/thunder.wav beat 0.8",
        ],
        "a track that does not load plays nothing"
    );
}

/// Phase 39b through a cook: a sound marked to stream goes into the pack with its side-car and
/// is stored as it is, so a packaged game streams it from the pack a piece at a time rather than
/// decoding it whole; an unmarked sound in the same pack does not stream.
#[test]
fn a_marked_sound_streams_from_the_pack() {
    use ackee_engine::cook::{CookOptions, cook_to_file};
    use ackee_engine::vfs;
    let dir = assets("stream_cook");
    std::fs::write(dir.join("sounds/rain.wav.stream"), "").unwrap();
    let pack_path = dir.with_extension("ackpak");
    cook_to_file(
        &CookOptions {
            root: dir.clone(),
            cache: None,
            ..Default::default()
        },
        &pack_path,
    )
    .unwrap();
    let pack = vfs::Pack::open(&pack_path).unwrap();
    assert!(
        pack.contains("sounds/rain.wav.stream"),
        "the side-car is packed"
    );
    assert!(
        !pack.entry("sounds/rain.wav").unwrap().is_compressed(),
        "a sound that streams is stored as it is"
    );

    let root = dir.with_file_name("stream_cook_mounted");
    vfs::mount(&root, pack);
    let rain = root.join("sounds/rain.wav");
    let wind = root.join("sounds/wind.wav");
    let size = vfs::size(&rain).unwrap();
    assert!(size > 80_000, "a second of 16-bit audio: {size}");
    assert!(ackee_engine::audio::wants_stream(&rain, size, None));
    assert!(!ackee_engine::audio::wants_stream(&wind, size, None));
    assert!(
        !vfs::open(&rain).unwrap().is_in_memory(),
        "read from the pack in pieces"
    );
    ackee_engine::audio::open_streaming(&rain).expect("it decodes from the pack");
    vfs::unmount(&root);
}
