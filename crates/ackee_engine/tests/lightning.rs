//! Storms in a running world: the bolt a seed builds, the frames it is drawn for, the flash
//! it lends the sun, the thunder that follows it, and a storm that hashes the same however
//! many threads ran it.
//!
//! Headless, like `weather.rs`, and for the same reason: everything here is arithmetic and
//! entities. The one thing a GPU would decide — whether the bolt's emissive actually blooms —
//! is the renderer's half of this milestone and is tested there.

use std::path::{Path, PathBuf};

use ackee_engine::core::FixedTime;
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{add_game_systems, spawn_scene};
use ackee_engine::lightning::{LightningBolt, bolt_mesh};
use ackee_engine::prelude::*;
use ackee_engine::scene::EngineRequests;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::weather::{LightningStrike, Weather, WeatherField};
use ackee_engine::{Schedule, Stage};

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

/// A scene with a sun, a camera at the origin and weather that says nothing about storms, so
/// that every test here decides for itself when lightning strikes.
///
/// `lightning_rate` is left at zero on purpose: a bolt drawn by the scheduler as well as by
/// the test would make "the bolt is gone after three ticks" a statement about luck.
const LEVEL: &str = r#"(
    environment: (
        seed: 5,
        weather: Some((
            time_of_day: 21.5,
            latitude: 50.0,
            date: 200,
            cloud_cover: 0.95,
            precipitation: (kind: Rain, intensity: 0.5),
            wind: (direction: 200.0, speed: 14.0, gustiness: 0.6),
            temperature: 11.0,
            cloud_base: 1500.0,
            bolt_frames: 3,
            flash_frames: 2,
            thunder: Some("sounds/thunder.wav"),
        )),
    ),
    entities: [
        (name: Some("Sun"), directional_light: Some((sun: true, intensity: 1.25))),
        (name: Some("Camera"), camera: Some(())),
    ],
)"#;

fn scratch(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/lightning")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content/weather")).unwrap();
    for preset in ["clear", "storm"] {
        let file = format!("{preset}.weather.ron");
        std::fs::copy(
            repository.join("content/weather").join(&file),
            dir.join("content/weather").join(&file),
        )
        .unwrap();
    }
    dir
}

fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    // The game plugin owns this in a real run; a bare world needs it before anything can ask
    // for a sound.
    world.insert_resource(EngineRequests::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

fn schedule() -> Schedule {
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);
    schedule
}

/// One tick of the fixed stage, then the post-update systems the flash needs.
///
/// `update_sun_and_moon` is called directly rather than through `Stage::PostUpdate` because
/// the flash is the only thing in that stage this file has an opinion about, and the rest of
/// it (transforms, volumes, the network) would only be noise.
fn tick(schedule: &mut Schedule, world: &mut World) {
    world
        .resource_mut::<FixedTime>()
        .expect("a fixed clock")
        .begin_step();
    schedule.run_stage(Stage::FixedUpdate, world);
    ackee_engine::weather::update_sun_and_moon(world);
}

/// Hands the weather a bolt to fire on the next tick, as the network hands a client the
/// server's.
fn strike_at(world: &mut World, position: Vec3, seed: u64) {
    let tick = world.resource::<FixedTime>().map_or(0, FixedTime::tick);
    world
        .resource_mut::<Weather>()
        .expect("the scene has weather")
        .receive_strike(LightningStrike {
            tick,
            position,
            seed,
        });
}

/// Every bolt entity in the world, by name.
fn bolts(world: &World) -> Vec<String> {
    let mut names: Vec<String> = world
        .query_ref::<(&ackee_engine::scene::Name, &LightningBolt)>()
        .map(|(name, _)| name.0.clone())
        .collect();
    names.sort();
    names
}

fn sun(world: &World) -> DirectionalLight {
    *world
        .query_ref::<&DirectionalLight>()
        .find(|light| light.sun)
        .expect("the scene has a sun")
}

// ----- (a) the same seed is the same bolt ------------------------------------------------

/// FNV-1a over every byte of the geometry: the positions, the normals, the UVs and the
/// indices, in order. Two bolts that agree on this number are the same bolt down to the last
/// bit of the last float, which is the only agreement worth having between two machines.
fn mesh_hash(mesh: &ackee_engine::asset::MeshData) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: [u8; 4]| {
        for byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for value in mesh.positions.iter().chain(&mesh.normals).flatten() {
        eat(value.to_bits().to_le_bytes());
    }
    for value in mesh.uvs.iter().flatten() {
        eat(value.to_bits().to_le_bytes());
    }
    for index in &mesh.indices {
        eat(index.to_le_bytes());
    }
    hash
}

/// Two runs of the same scene, each fed the same strikes at the same ticks, build meshes that
/// are equal byte for byte.
#[test]
fn two_runs_with_one_seed_build_identical_bolts() {
    let run = |name: &str| {
        let dir = scratch(name);
        let mut world = world_with(&dir, LEVEL);
        let mut schedule = schedule();
        let mut hashes = Vec::new();
        for step in 0..300u64 {
            // Three bolts, at ticks the two runs agree on, in places they agree on.
            if step % 100 == 40 {
                let angle = step as f32 * 0.37;
                let position = Vec3::new(angle.cos() * 400.0, 0.0, angle.sin() * 400.0);
                strike_at(&mut world, position, 0xB0_1700 + step);
            }
            tick(&mut schedule, &mut world);
            let weather = world.resource::<Weather>().expect("weather");
            for strike in &weather.strikes {
                hashes.push(mesh_hash(&bolt_mesh(strike, weather.cloud_base)));
            }
        }
        hashes
    };
    let first = run("determinism-a");
    assert_eq!(first.len(), 3, "three bolts came down");
    assert_eq!(first, run("determinism-b"), "and they are the same bolts");

    // And a different seed is a different bolt, so the check above is not passing on an empty
    // promise.
    let one = LightningStrike {
        tick: 1,
        position: Vec3::ZERO,
        seed: 1,
    };
    let other = LightningStrike { seed: 2, ..one };
    assert_ne!(
        mesh_hash(&bolt_mesh(&one, 1_500.0)),
        mesh_hash(&bolt_mesh(&other, 1_500.0))
    );
}

// ----- (b) the flash -----------------------------------------------------------------------

/// The flash lasts exactly `flash_frames` ticks, and what it borrowed from the sun comes back
/// bit for bit.
#[test]
fn the_flash_lasts_the_configured_frames_and_gives_the_sun_back() {
    let dir = scratch("flash");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    tick(&mut schedule, &mut world);

    let before = sun(&world);
    let rotation = world
        .query_ref::<(&Transform, &DirectionalLight)>()
        .find(|(_, light)| light.sun)
        .map(|(transform, _)| transform.rotation)
        .expect("a sun");
    assert!(world.resource::<Weather>().unwrap().flash().is_none());

    strike_at(&mut world, Vec3::new(300.0, 0.0, 0.0), 42);
    let frames = world.resource::<Weather>().unwrap().flash_frames;
    assert_eq!(frames, 2, "the scene asked for two");

    let mut raised = 0;
    for _ in 0..8 {
        tick(&mut schedule, &mut world);
        let flash = world.resource::<Weather>().unwrap().flash();
        let now = sun(&world);
        match flash {
            Some(flash) => {
                raised += 1;
                assert!(
                    now.intensity > before.intensity,
                    "the sun is brighter while a bolt is up: {}",
                    now.intensity
                );
                assert!((0.0..=1.0).contains(&flash.strength), "{flash:?}");
                assert!(
                    flash.direction.y > 0.0,
                    "the light comes from up where the bolt is: {:?}",
                    flash.direction
                );
            }
            None => assert_eq!(
                now.intensity, before.intensity,
                "and exactly as bright as it was once the bolt has gone"
            ),
        }
    }
    assert_eq!(raised, frames, "the flash lasted the configured frames");

    // Bit for bit, colour as well as intensity, and the clock has the sun's rotation back.
    let after = sun(&world);
    assert_eq!(after.intensity.to_bits(), before.intensity.to_bits());
    assert_eq!(
        after.color.map(f32::to_bits),
        before.color.map(f32::to_bits)
    );
    let now = world
        .query_ref::<(&Transform, &DirectionalLight)>()
        .find(|(_, light)| light.sun)
        .map(|(transform, _)| transform.rotation)
        .expect("a sun");
    assert!(
        now.angle_between(rotation).abs() < 1e-3,
        "the clock has the sun back: {now:?} was {rotation:?}"
    );
}

/// The gust and the rain spike with the bolt and decay away again, and both are in the hash.
#[test]
fn a_bolt_spikes_the_gust_and_the_rain_and_both_decay() {
    let dir = scratch("spikes");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    tick(&mut schedule, &mut world);
    let quiet = {
        let weather = world.resource::<Weather>().unwrap();
        (weather.gust(), weather.precipitation_intensity())
    };

    strike_at(&mut world, Vec3::new(250.0, 0.0, 120.0), 7);
    tick(&mut schedule, &mut world);
    let weather = world.resource::<Weather>().unwrap();
    assert!(
        weather.gust() >= quiet.0 + 5.0,
        "a downdraught arrives with the bolt: {} was {}",
        weather.gust(),
        quiet.0
    );
    assert!(
        weather.precipitation_intensity() >= quiet.1 + 0.15,
        "and it rains harder: {}",
        weather.precipitation_intensity()
    );

    // Three seconds later both are back: the gust decays over two and the rain over three.
    for _ in 0..(3.0 / STEP) as u32 + 2 {
        tick(&mut schedule, &mut world);
    }
    let weather = world.resource::<Weather>().unwrap();
    assert_eq!(
        weather.precipitation_intensity(),
        quiet.1,
        "the pulse is spent"
    );
    assert!(
        weather.gust() < quiet.0 + 1.0,
        "and so is the downdraught: {}",
        weather.gust()
    );
    // A save taken in the middle of a pulse writes the weather down, not the squall.
    assert_eq!(
        weather.to_desc().precipitation.intensity,
        weather.field(WeatherField::PrecipitationIntensity)
    );
}

// ----- (c) the bolt entity -----------------------------------------------------------------

/// A bolt is in the world for exactly `bolt_frames` ticks and gone on the next one.
#[test]
fn a_bolt_entity_lives_for_the_configured_frames() {
    let dir = scratch("frames");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    tick(&mut schedule, &mut world);
    assert!(bolts(&world).is_empty());

    let frames = world.resource::<Weather>().unwrap().bolt_frames;
    assert_eq!(frames, 3);
    let at = world.resource::<FixedTime>().unwrap().tick();
    strike_at(&mut world, Vec3::new(0.0, 0.0, -600.0), 11);

    let mut alive = 0;
    for _ in 0..8 {
        tick(&mut schedule, &mut world);
        let names = bolts(&world);
        if names.is_empty() {
            continue;
        }
        alive += 1;
        assert_eq!(names, [format!("lightning {at}")], "named for its tick");
    }
    assert_eq!(alive, frames, "drawn for a few frames and then gone");
    assert!(bolts(&world).is_empty(), "and gone for good");
}

/// However hard it strikes, no more than the pool's worth of bolts stand at once.
#[test]
fn a_storm_never_has_more_bolts_alive_than_the_pool_holds() {
    let dir = scratch("cap");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    for step in 0..120u64 {
        // A bolt every tick, which is sixty a second and about six hundred times a real storm.
        strike_at(&mut world, Vec3::new(step as f32, 0.0, 0.0), step);
        tick(&mut schedule, &mut world);
        assert!(
            bolts(&world).len() <= ackee_engine::lightning::MAX_BOLTS,
            "{} bolts alive on step {step}",
            bolts(&world).len()
        );
    }
}

// ----- (d) thunder -------------------------------------------------------------------------

/// A strike a kilometre away is heard 2.9 seconds later, on the tick sound reaches the camera.
#[test]
fn a_strike_a_kilometre_away_is_heard_when_the_sound_arrives() {
    let dir = scratch("thunder");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    tick(&mut schedule, &mut world);
    // The camera is at the origin, so this is a kilometre off.
    strike_at(&mut world, Vec3::new(1_000.0, 0.0, 0.0), 3);

    // 1000 / 343 = 2.915 s, which is 174.9 steps of a sixtieth, rounded up: the tick the bolt
    // fires on plus 175.
    let mut heard = None;
    for step in 0..400u64 {
        tick(&mut schedule, &mut world);
        let sounds = &world.resource::<EngineRequests>().unwrap().sounds;
        if let Some((path, volume)) = sounds.first() {
            assert_eq!(path, "sounds/thunder.wav");
            // 1 / (1 + 1000 / 500) is a third.
            assert!((volume - 1.0 / 3.0).abs() < 1e-4, "{volume}");
            heard = Some(step);
            break;
        }
    }
    assert_eq!(
        heard,
        Some(175),
        "thunder arrives 175 ticks after the flash, not with it"
    );
}

/// A scene that names no thunder is a silent storm rather than a panic.
#[test]
fn a_storm_with_no_thunder_sound_plays_nothing() {
    let dir = scratch("silent");
    let level = LEVEL.replace(r#"thunder: Some("sounds/thunder.wav"),"#, "");
    let mut world = world_with(&dir, &level);
    let mut schedule = schedule();
    strike_at(&mut world, Vec3::new(100.0, 0.0, 0.0), 1);
    for _ in 0..240 {
        tick(&mut schedule, &mut world);
    }
    assert!(
        world
            .resource::<EngineRequests>()
            .unwrap()
            .sounds
            .is_empty()
    );
    assert!(
        world.resource::<Weather>().unwrap().thunder.is_none(),
        "the scene said nothing, so the weather says nothing"
    );
}

// ----- (e) the hash ------------------------------------------------------------------------

/// A storm's hash after a run of bolts, spikes and flashes, which two processes at different
/// worker counts have to agree on.
fn storm_hash() -> u64 {
    let dir = scratch("hash");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    world
        .resource_mut::<Weather>()
        .unwrap()
        .snap(WeatherField::LightningRate, 120.0);
    for _ in 0..3_000 {
        tick(&mut schedule, &mut world);
    }
    let weather = world.resource::<Weather>().unwrap();
    assert_eq!(weather.tick(), 3_000);
    weather.hash()
}

#[test]
fn a_storm_hashes_the_same_across_runs_and_thread_counts() {
    let first = storm_hash();
    assert_eq!(first, storm_hash(), "twice in one process");

    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process, so a different worker count
    // means a different process. The same shape as the weather, hair and cloth determinism
    // tests.
    if std::env::var_os("ACKEE_LIGHTNING_CHILD").is_some() {
        println!("LIGHTNING {first}");
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "a_storm_hashes_the_same_across_runs_and_thread_counts",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_LIGHTNING_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("LIGHTNING "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("LIGHTNING ").trim(),
            first.to_string(),
            "with ACKEE_THREADS={threads}\n{text}"
        );
    }
}

/// A storm that struck really did leave a mark: the hash would be a promise about nothing if
/// the flash and the spikes were outside it.
#[test]
fn the_hash_carries_what_a_bolt_left_behind() {
    let dir = scratch("hash-carries");
    let mut world = world_with(&dir, LEVEL);
    let mut schedule = schedule();
    tick(&mut schedule, &mut world);
    let quiet = world.resource::<Weather>().unwrap().hash();

    let mut struck = world.resource::<Weather>().unwrap().clone();
    struck.receive_strike(LightningStrike {
        tick: 1,
        position: Vec3::new(50.0, 0.0, 0.0),
        seed: 99,
    });
    struck.advance(STEP, 2, Vec3::ZERO);
    let mut quiet_next = world.resource::<Weather>().unwrap().clone();
    quiet_next.advance(STEP, 2, Vec3::ZERO);
    assert_ne!(struck.hash(), quiet_next.hash(), "the bolt is in the hash");

    // And still, a second later, when the strike itself is long out of `strikes`.
    for tick in 3..63 {
        struck.advance(STEP, tick, Vec3::ZERO);
        quiet_next.advance(STEP, tick, Vec3::ZERO);
    }
    assert!(struck.strikes.is_empty());
    assert_ne!(
        struck.hash(),
        quiet_next.hash(),
        "and its downdraught still is"
    );
    assert_ne!(quiet, quiet_next.hash(), "the clock moved either way");
}
