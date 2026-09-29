//! Reverb zones and the bus reverb in a real headless run.
//!
//! No device: the game plugin inserts a silent [`Audio`], which records every reverb change as
//! a report line, so what these tests read is what a replay compares.

use std::path::PathBuf;

use ackee_engine::audio::{Audio, Bus, ReverbPreset, ReverbSettings};
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::prelude::*;
use ackee_engine::reverb_zones::{BusReverbs, ZONE_EASE};
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

/// A mine-wide tunnel zone (priority 0, hard edge) with a station in its middle (priority 1,
/// fading in over two metres), and a camera far outside both.
const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), camera: Some(()), transform: (translation: (100.0, 0.0, 0.0))),
    (name: Some("Mine"), reverb_zone: Some((half_extents: (50.0, 10.0, 50.0), preset: Tunnel,
                                            blend: 0.0))),
    (name: Some("Station"), transform: (translation: (0.0, 0.0, 0.0)),
     reverb_zone: Some((half_extents: (5.0, 3.0, 5.0), preset: Station, blend: 2.0,
                        priority: 1))),
])"#;

fn run(name: &str) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/reverb")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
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

/// Puts the camera at a point and steps a few frames so the zones have heard it.
fn walk_to(sim: &mut Simulation, at: Vec3) {
    let camera = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, name)| name.0 == "Camera")
        .map(|(entity, _)| entity)
        .unwrap();
    sim.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation = at;
    for _ in 0..3 {
        sim.step().unwrap();
    }
}

fn heard(sim: &Simulation) -> ReverbSettings {
    sim.world().resource::<BusReverbs>().unwrap().heard()
}

fn reverb(sim: &Simulation, bus: Bus) -> ReverbSettings {
    sim.world().resource::<Audio>().unwrap().bus_reverb(bus)
}

#[test]
fn the_listener_hears_the_zone_it_stands_in_and_both_at_a_doorway() {
    let mut sim = run("zones");
    sim.step().unwrap();
    assert!(heard(&sim).is_off(), "outside every zone");
    assert!(GameReport::capture(sim.world()).sounds.is_empty());

    walk_to(&mut sim, Vec3::new(20.0, 0.0, 0.0));
    assert_eq!(heard(&sim), ReverbPreset::Tunnel.settings());
    assert_eq!(reverb(&sim, Bus::Sfx), ReverbPreset::Tunnel.settings());
    assert_eq!(reverb(&sim, Bus::Ambience), ReverbPreset::Tunnel.settings());
    assert!(
        reverb(&sim, Bus::Music).is_off(),
        "the music is not in the room"
    );

    walk_to(&mut sim, Vec3::ZERO);
    assert!(heard(&sim).distance(ReverbPreset::Station.settings()) < 1e-6);

    // Half way through the station's two-metre blend: half of each.
    walk_to(&mut sim, Vec3::new(4.0, 0.0, 0.0));
    let door = heard(&sim);
    let (station, tunnel) = (
        ReverbPreset::Station.settings(),
        ReverbPreset::Tunnel.settings(),
    );
    assert!((door.mix - (station.mix + tunnel.mix) * 0.5).abs() < 1e-5);
    assert!((door.feedback - (station.feedback + tunnel.feedback) * 0.5).abs() < 1e-5);

    walk_to(&mut sim, Vec3::new(100.0, 0.0, 0.0));
    assert!(reverb(&sim, Bus::Sfx).is_off(), "and off again outside");

    let report = GameReport::capture(sim.world());
    assert_eq!(
        report.sounds,
        [
            "bus ambience reverb 0.25 0.55 0.6 0.008 0.25",
            "bus sfx reverb 0.25 0.55 0.6 0.008 0.25",
            "bus ambience reverb 0.2 0.45 0.5 0.012 0.25",
            "bus sfx reverb 0.2 0.45 0.5 0.012 0.25",
            "bus ambience reverb 0.225 0.5 0.55 0.01 0.25",
            "bus sfx reverb 0.225 0.5 0.55 0.01 0.25",
            "bus ambience reverb off 0.25",
            "bus sfx reverb off 0.25",
        ]
    );
    assert_eq!(ZONE_EASE, 0.25);
}

#[test]
fn gameplay_holds_a_bus_until_it_hands_it_back() {
    let mut sim = run("override");
    walk_to(&mut sim, Vec3::new(20.0, 0.0, 0.0));
    let cavern = ReverbPreset::Cavern.settings();
    ackee_engine::audio::set_bus_reverb(sim.world_mut(), Bus::Sfx, cavern, 1.0);
    sim.step().unwrap();
    assert!(
        sim.world()
            .resource::<BusReverbs>()
            .unwrap()
            .is_overridden(Bus::Sfx)
    );

    // Walking into the station moves the ambience and leaves the held sfx bus alone.
    walk_to(&mut sim, Vec3::ZERO);
    assert_eq!(reverb(&sim, Bus::Sfx), cavern);
    assert_eq!(
        reverb(&sim, Bus::Ambience),
        ReverbPreset::Station.settings()
    );

    // Handed back: it eases to what the zones give it now.
    ackee_engine::audio::clear_bus_reverb(sim.world_mut(), Bus::Sfx, 0.5);
    sim.step().unwrap();
    assert_eq!(reverb(&sim, Bus::Sfx), ReverbPreset::Station.settings());
    // Music is never a zone's: handed back, it goes dry.
    ackee_engine::audio::set_bus_reverb(sim.world_mut(), Bus::Music, cavern, 0.0);
    ackee_engine::audio::clear_bus_reverb(sim.world_mut(), Bus::Music, 0.0);
    sim.step().unwrap();
    assert!(reverb(&sim, Bus::Music).is_off());

    let report = GameReport::capture(sim.world());
    assert_eq!(
        &report.sounds[2..],
        [
            "bus sfx reverb 0.45 0.88 0.3 0.045 1",
            "bus ambience reverb 0.2 0.45 0.5 0.012 0.25",
            "bus sfx reverb 0.2 0.45 0.5 0.012 0.5",
            "bus music reverb 0.45 0.88 0.3 0.045 0",
            "bus music reverb off 0",
        ]
    );
}

#[test]
fn two_runs_of_the_same_walk_write_the_same_lines() {
    let walk = |name: &str| {
        let mut sim = run(name);
        for step in 0..60 {
            // Out of the station across its blend and into the tunnel, a little each frame.
            let camera = sim
                .world()
                .query_ref::<(Entity, &Name)>()
                .find(|(_, name)| name.0 == "Camera")
                .map(|(entity, _)| entity)
                .unwrap();
            sim.world_mut()
                .get_mut::<Transform>(camera)
                .unwrap()
                .translation = Vec3::new(step as f32 * 0.15, 0.0, 0.0);
            sim.step().unwrap();
        }
        GameReport::capture(sim.world()).sounds
    };
    let first = walk("walk_a");
    assert!(first.len() > 4, "{first:?}");
    assert!(
        first.len() < 30,
        "a walk through a doorway is a handful of lines, not one a tick: {first:?}"
    );
    assert_eq!(first, walk("walk_b"));
}
