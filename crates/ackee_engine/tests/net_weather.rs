//! The weather over the loopback with 150 ms of latency and 5 % loss: a client joining
//! mid-storm converges within a second, stays within tolerance through a two-minute storm, and
//! draws every bolt the server drew, in the same place with the same seed.
//!
//! Headless and without sleeping: both sessions are stepped by hand, as `net_loopback.rs`
//! does, so a two-minute storm at 60 Hz is 7,200 frames of arithmetic rather than two minutes
//! of waiting.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::weather::{LightningStrike, WEATHER_FIELDS, Weather, WeatherField, WeatherState};

/// The link every test here runs over, which is the one the roadmap names.
const CONDITIONS: NetworkConditions = NetworkConditions {
    latency: Duration::from_millis(150),
    jitter: Duration::ZERO,
    loss: 0.05,
    duplicate: 0.0,
    reorder: 0.0,
};

/// How far apart the two machines' unit fields may be once converged.
const UNIT_TOLERANCE: f32 = 0.02;
/// And how far apart their clocks may be, in hours. The scene's day is 600 real seconds, so a
/// tenth of a second of drift is 24 * 0.1 / 600 hours.
const CLOCK_TOLERANCE: f32 = 24.0 * 0.1 / 600.0;

/// A scene in a storm with the clock running, so the client has a clock, transitions and
/// lightning to keep up with all at once. The lightning rate is high enough that a
/// two-minute storm draws tens of bolts rather than one or none.
const LEVEL: &str = r#"(
    environment: (
        seed: 21,
        weather: Some((
            time_of_day: 21.0,
            day_length: 600.0,
            advance_time: true,
            latitude: 48.0,
            date: 300,
            cloud_cover: 0.2,
            wind: (direction: 30.0, speed: 3.0, gustiness: 0.2),
            temperature: 9.0,
        )),
    ),
    entities: [
        (id: Some(1), name: Some("Sun"), directional_light: Some((sun: true))),
    ],
)"#;

/// The same scene with nothing said about weather: a client of a weather server that has none
/// of its own must run exactly as it did before any of this.
const NO_WEATHER: &str = r#"(
    environment: (seed: 21),
    entities: [(id: Some(1), name: Some("Sun"), directional_light: Some(()))],
)"#;

fn assets(test: &str, level: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/net-weather")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content/weather")).unwrap();
    for preset in ["clear", "storm", "blizzard"] {
        let file = format!("{preset}.weather.ron");
        std::fs::copy(
            repository.join("content/weather").join(&file),
            dir.join("content/weather").join(&file),
        )
        .unwrap();
    }
    std::fs::write(dir.join("level.ron"), level).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

fn weather(game: &Simulation) -> &Weather {
    game.world()
        .resource::<Weather>()
        .expect("a scene with weather")
}

/// The largest difference between the two machines' fields, and which field it was on.
fn worst_field(server: &Weather, client: &Weather) -> (WeatherField, f32) {
    WEATHER_FIELDS
        .iter()
        .map(|&field| {
            // The bearing wraps, so compare the short way round rather than across zero.
            let (a, b) = (server.field(field), client.field(field));
            let difference = match field {
                WeatherField::WindDirection => {
                    let turn = (b - a + 180.0).rem_euclid(360.0) - 180.0;
                    // A bearing is degrees rather than a unit, so scale it into the same
                    // tolerance: a degree of wind is nothing beside a hundredth of cloud.
                    turn.abs() / 360.0
                }
                // The wind is metres a second and the temperature degrees; both are held to
                // the same fraction of a sensible range rather than to an absolute.
                WeatherField::WindSpeed => (b - a).abs() / 40.0,
                WeatherField::Temperature => (b - a).abs() / 40.0,
                WeatherField::LightningRate => (b - a).abs() / 60.0,
                _ => (b - a).abs(),
            };
            (field, difference)
        })
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .expect("there are fields")
}

/// Every lightning bolt standing in a world this frame, by name.
///
/// `ackee_engine::lightning` names a bolt for the tick the *weather* decided on it, which for
/// a bolt a client received late is still the server's tick — so the two machines' names are
/// comparable even though the frames they were spawned on are not.
fn drawn(game: &Simulation) -> Vec<String> {
    game.world()
        .query_ref::<(&Name, &ackee_engine::lightning::LightningBolt)>()
        .map(|(name, _)| name.0.clone())
        .collect()
}

/// Runs a client and a server for `frames`, collecting every bolt each machine fired and
/// every bolt each machine *drew*, and holding the two within tolerance twice a second along
/// the way.
///
/// Twice a second rather than every frame because the comparison costs more than the step
/// does and nothing drifts apart in eight frames that would not still be apart in thirty. The
/// bolts drawn are gathered every frame, though: a bolt is on screen for three ticks, so a
/// check twice a second would miss most of them.
fn run(
    server: &mut Simulation,
    client: &mut Simulation,
    frames: usize,
    mut each: impl FnMut(usize, &mut Simulation),
) -> (Bolts, Bolts) {
    let mut theirs = Bolts::default();
    let mut ours = Bolts::default();
    for frame in 0..frames {
        each(frame, server);
        server.step().unwrap();
        theirs
            .strikes
            .extend(weather(server).strikes.iter().copied());
        theirs.drawn.extend(drawn(server));
        client.step().unwrap();
        ours.strikes.extend(weather(client).strikes.iter().copied());
        ours.drawn.extend(drawn(client));
        // Every change the script makes below is a target rather than a snap, so no value
        // jumps and the two are comparable on every one of these.
        if frame.is_multiple_of(30) {
            let (field, apart) = worst_field(weather(server), weather(client));
            assert!(
                apart <= UNIT_TOLERANCE,
                "frame {frame}: {field:?} is {apart} apart"
            );
        }
    }
    (theirs, ours)
}

/// What one machine did about lightning over a run: the bolts it fired, and the bolt entities
/// it put in the world for them.
#[derive(Debug, Default)]
struct Bolts {
    strikes: Vec<LightningStrike>,
    drawn: std::collections::BTreeSet<String>,
}

/// A server twenty seconds into a storm that takes a minute to arrive, and a client that has
/// just called `start_client` and has not stepped once — so nothing has reached it yet and its
/// weather is still the one its own scene loaded.
///
/// Twenty seconds into a minute is deliberately the steepest part of the eased curve, which is
/// where a client that was told only "the wetness is 0.26" and left to hold there would come
/// apart fastest.
fn mid_storm(test: &str) -> (Simulation, Simulation) {
    let dir = assets(test, LEVEL);
    let hub = LoopbackHub::with_seed(21);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    // The server is well into a storm before anyone joins, which is what makes the client's
    // first message a correction rather than a no-op.
    ackee_engine::weather::apply_preset_named(server.world_mut(), "storm", 60.0).unwrap();
    step(&mut [&mut server], 1_200);
    start_client(client.world_mut(), hub.client_with_conditions(CONDITIONS)).unwrap();
    (server, client)
}

/// The same, stepped until the client is in the game and has the weather.
fn joined(test: &str) -> (Simulation, Simulation) {
    let (mut server, mut client) = mid_storm(test);
    while !client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .session
        .is_joined()
    {
        step(&mut [&mut server, &mut client], 1);
    }
    step(&mut [&mut server, &mut client], 60);
    (server, client)
}

#[test]
fn a_client_joining_mid_storm_converges_within_a_second() {
    let (mut server, mut client) = mid_storm("converge");
    // Before any message the client is in the weather its own scene loaded, which is not the
    // storm the server has been in for four seconds.
    let (field, apart) = worst_field(weather(&server), weather(&client));
    assert!(
        apart > UNIT_TOLERANCE,
        "the two start apart, or this test proves nothing: {field:?} {apart}"
    );

    // One second at 60 Hz, over a link that delays every packet by 150 ms and drops one in
    // twenty. That second has to cover the handshake as well as the weather.
    step(&mut [&mut server, &mut client], 60);
    let (field, apart) = worst_field(weather(&server), weather(&client));
    assert!(
        apart <= UNIT_TOLERANCE,
        "converged within a second: {field:?} is {apart} apart"
    );
    let clocks = (weather(&server).time_of_day - weather(&client).time_of_day).abs();
    assert!(
        clocks <= CLOCK_TOLERANCE,
        "the clocks agree: {clocks} hours"
    );
    assert!(
        !weather(&client).has_authority() && weather(&server).has_authority(),
        "the server decides and the client does not"
    );
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .stats
            .weather_messages
            >= 1,
        "the welcome brought the weather with it"
    );
}

/// Two minutes of storm: the two stay within tolerance throughout, every bolt the server drew
/// reaches the client with the same seed and position, and the traffic stays at the beat.
#[test]
fn the_two_stay_together_through_a_two_minute_storm() {
    let (mut server, mut client) = joined("storm");
    // Sixty strikes a minute rather than the storm preset's six: a test about whether every
    // bolt arrives wants tens of them rather than the handful two minutes of a believable
    // storm would draw. It is snapped before the run rather than inside it so that the run's
    // own tolerance check never sees the one frame where the server has jumped and the
    // client's copy of the jump is still in the post.
    server
        .world_mut()
        .resource_mut::<Weather>()
        .unwrap()
        .snap(WeatherField::LightningRate, 60.0);
    step(&mut [&mut server, &mut client], 60);

    // 7,200 ticks at 60 Hz. The server asks for something new four times along the way, which
    // is what the "at every transition" half of the rule is for.
    let (theirs, ours) = run(&mut server, &mut client, 7_200, |frame, server| {
        match frame {
            1_200 => {
                let weather = server.world_mut().resource_mut::<Weather>().unwrap();
                weather.set_target(WeatherField::WindSpeed, 26.0, 20.0);
            }
            2_400 => {
                let weather = server.world_mut().resource_mut::<Weather>().unwrap();
                weather.set_target(WeatherField::FogDensity, 0.3, 30.0);
            }
            4_000 => {
                ackee_engine::weather::apply_preset_named(server.world_mut(), "blizzard", 40.0)
                    .unwrap();
                // The blizzard names `lightning_rate: 0`, and this test wants bolts for the
                // whole two minutes, so it is put back over the same forty seconds.
                let weather = server.world_mut().resource_mut::<Weather>().unwrap();
                weather.set_target(WeatherField::LightningRate, 60.0, 40.0);
            }
            5_600 => {
                let weather = server.world_mut().resource_mut::<Weather>().unwrap();
                weather.set_target(WeatherField::CloudCover, 0.1, 60.0);
            }
            _ => {}
        }
    });

    let (field, apart) = worst_field(weather(&server), weather(&client));
    assert!(
        apart <= UNIT_TOLERANCE,
        "still together after two minutes: {field:?} is {apart} apart"
    );
    let clocks = (weather(&server).time_of_day - weather(&client).time_of_day).abs();
    assert!(
        clocks <= CLOCK_TOLERANCE,
        "the clocks agree: {clocks} hours"
    );
    assert_eq!(
        weather(&server).preset_name(),
        weather(&client).preset_name(),
        "and on which preset is in force"
    );

    // Every bolt, in the same place, from the same seed. The client's copy may fire a tick or
    // two later than the server's, which is why they are compared by seed rather than by tick.
    assert!(
        theirs.strikes.len() >= 10,
        "a storm struck: {} bolts",
        theirs.strikes.len()
    );
    let mut missing = Vec::new();
    for strike in &theirs.strikes {
        match ours.strikes.iter().find(|ours| ours.seed == strike.seed) {
            Some(mine) => {
                assert_eq!(mine.position, strike.position, "the same place");
                assert_eq!(mine.tick, strike.tick, "and the same tick to name it by");
            }
            None => missing.push(strike.seed),
        }
    }
    assert!(
        missing.is_empty(),
        "{} bolts lost: {missing:?}",
        missing.len()
    );
    assert_eq!(
        ours.strikes.len(),
        theirs.strikes.len(),
        "and the client drew none of its own"
    );

    // And a bolt that both machines agree on is a bolt both machines *drew*: the same entity,
    // under the same name, standing in both worlds. The client's copy is up a few frames later
    // than the server's, so the last bolt of the run may still have been in the post when the
    // loop ended -- everything before it has to be there.
    assert!(
        ours.drawn.is_subset(&theirs.drawn),
        "the client drew a bolt the server never did: {:?}",
        &ours.drawn - &theirs.drawn
    );
    let late = &theirs.drawn - &ours.drawn;
    assert!(
        late.len() <= 1,
        "{} of the server's bolts were never drawn on the client: {late:?}",
        late.len()
    );
    assert_eq!(
        theirs.drawn.len(),
        theirs.strikes.len(),
        "every bolt the server fired put an entity in its world"
    );

    // The beat: a message a second plus one per transition and one per bolt, not one a tick.
    let sent = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .stats
        .weather_messages;
    assert!(
        sent < 7_200 / 4,
        "the weather is not a per-tick stream: {sent} messages in 7,200 ticks"
    );
    assert!(sent >= 120, "but it does beat once a second: {sent}");
}

/// A client whose scene has no weather is the client it was before Phase 21: the server's
/// messages are dropped on the floor and nothing about the session changes.
#[test]
fn a_client_with_no_weather_of_its_own_is_unchanged() {
    let dir = assets("none", LEVEL);
    let plain = assets("none_client", NO_WEATHER);
    let hub = LoopbackHub::with_seed(5);
    let mut server = game(&dir);
    let mut client = game(&plain);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client_with_conditions(CONDITIONS)).unwrap();
    step(&mut [&mut server, &mut client], 300);
    assert!(
        client.world().resource::<Weather>().is_none(),
        "the client's scene said nothing about weather and still has none"
    );
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined(),
        "and it is still in the game"
    );
    assert_eq!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .stats
            .offenses,
        0,
        "the messages it cannot use are not misbehavior"
    );
}

/// The message itself, whole, through encode and decode. The round trip lives beside the
/// codec in `netplay::weather`; this is the state a running server actually produces.
#[test]
fn the_state_a_running_server_sends_is_the_state_a_client_applies() {
    let (mut server, _client) = joined("state");
    step(&mut [&mut server], 60);
    let sent: WeatherState = weather(&server).state();
    let mut mine = Weather::default();
    mine.set_authority(false);
    mine.apply_state(&sent);
    assert_eq!(mine.state().fields, sent.fields);
    assert_eq!(mine.time_of_day, sent.time_of_day);
    assert_eq!(mine.date, sent.date);
    assert_eq!(mine.preset_name(), sent.preset.as_deref());
    // The tick is this machine's own clock, so it is not taken from the message.
    assert_eq!(mine.tick(), 0);
}

// ----- Phase 53b: the weather over the world ------------------------------------------------

/// The storm scene with a weather map over it: a climate, a cold volume over the hill to the
/// east, a storm cell placed in the scene and a forecast that spawns one storm by the clock
/// and draws more from its seeded slots. The server is twenty seconds into it when the client
/// joins, so both kinds of storm are already out and drifting, and the forecast has moved on.
const MAP_LEVEL: &str = r#"(
    environment: (
        seed: 21,
        weather: Some((
            time_of_day: 21.0,
            day_length: 600.0,
            advance_time: true,
            latitude: 48.0,
            date: 300,
            cloud_cover: 0.4,
            precipitation: (kind: Auto, intensity: 0.3),
            wind: (direction: 270.0, speed: 6.0, gustiness: 0.2),
            temperature: 9.0,
            climate: Some((diurnal_range: 4.0, lapse_rate: 6.5, humidity: 0.5)),
            forecast: Some("days.forecast.ron"),
        )),
    ),
    entities: [
        (id: Some(1), name: Some("Sun"), directional_light: Some((sun: true))),
        (name: Some("Hill"), transform: (translation: (400.0, 0.0, 0.0)),
         weather_volume: Some((
             shape: Sphere(radius: 300.0),
             falloff: 80.0,
             priority: 1,
             weather: (temperature: Some(-6.0), kind: Some(Auto)),
         ))),
        (name: Some("Squall"), transform: (translation: (-500.0, 0.0, 120.0)),
         storm_cell: Some((radius: 250.0, precipitation: 1.0, lightning_rate: 0.0, wind: 6.0,
                           grow: 4.0, hold: 120.0, decay: 10.0, drift: 1.5, chill: 3.0))),
    ],
)"#;

/// Five seconds in the clock spawns a storm to the west; every quarter of a game hour (ten
/// seconds at this day's length) a seeded draw picks the weather and, more often than not, a
/// storm upwind.
const FORECAST: &str = r#"(
    entries: [(hour: 21.1, preset: "storm", transition: Some(30.0))],
    storms: [(hour: 21.05, at: (-900.0, -200.0),
              cell: (radius: 300.0, precipitation: 0.9, wind: 4.0, grow: 3.0, hold: 200.0,
                     decay: 20.0, drift: 1.0))],
    random: Some((every_hours: 0.25, presets: [("clear", 1.0), ("storm", 1.0)],
                  storm_chance: 0.75, storm_distance: 1200.0, transition: 20.0,
                  storm: (radius: 200.0, precipitation: 0.8, hold: 200.0, drift: 1.2))),
)"#;

/// How far apart a storm may be on the two machines, in metres, and how far apart in age, in
/// seconds: the client walks the server's storms on by its estimate of the trip, and the
/// estimate is all the error there is.
const STORM_TOLERANCE: f32 = 1.0;
const AGE_TOLERANCE: f32 = 0.1;

fn map(game: &Simulation) -> &ackee_engine::weather_map::WeatherMap {
    game.world()
        .resource::<ackee_engine::weather_map::WeatherMap>()
        .expect("a weather map")
}

/// The two machines' storms, volumes and forecast agree: the same storms by id, each within
/// tolerance of the other's place and age; the same volumes; the forecast at the same entry,
/// storm, cycle and slot, its clock within the weather's; and the field the same at points
/// across the map.
fn assert_maps_agree(server: &Simulation, client: &Simulation, when: &str) {
    let (theirs, ours) = (map(server), map(client));
    let ids = |m: &ackee_engine::weather_map::WeatherMap| {
        m.storms.iter().map(|s| s.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(theirs), ids(ours), "{when}: the same storms");
    for (a, b) in theirs.storms.iter().zip(&ours.storms) {
        let apart = ((a.position[0] - b.position[0]).powi(2)
            + (a.position[1] - b.position[1]).powi(2))
        .sqrt();
        assert!(
            apart <= STORM_TOLERANCE,
            "{when}: storm {} is {apart} m apart",
            a.id
        );
        assert!(
            (a.age - b.age).abs() <= AGE_TOLERANCE,
            "{when}: storm {} is {} s apart in age",
            a.id,
            (a.age - b.age).abs()
        );
        assert_eq!(a.desc, b.desc, "{when}: storm {} is the same storm", a.id);
    }
    assert_eq!(
        theirs.volumes.len(),
        ours.volumes.len(),
        "{when}: the volumes"
    );
    for (a, b) in theirs.volumes.iter().zip(&ours.volumes) {
        assert_eq!((&a.desc, a.center), (&b.desc, b.center), "{when}: a volume");
    }
    let (a, b) = (
        theirs.forecast.as_ref().expect("the server's forecast"),
        ours.forecast.as_ref().expect("the client's forecast"),
    );
    assert_eq!(
        (a.entries_done, a.storms_done, a.cycle, a.slot),
        (b.entries_done, b.storms_done, b.cycle, b.slot),
        "{when}: the forecast stands at the same place"
    );
    assert!(
        (a.hours - b.hours).abs() <= f64::from(CLOCK_TOLERANCE),
        "{when}: the forecast's clocks are {} hours apart",
        (a.hours - b.hours).abs()
    );
    for x in [-900.0f32, -400.0, 0.0, 400.0, 900.0] {
        for z in [-300.0f32, 0.0, 300.0] {
            let point = ackee_engine::prelude::Vec3::new(x, 20.0, z);
            let theirs = ackee_engine::weather_map::weather_at(server.world(), point).unwrap();
            let ours = ackee_engine::weather_map::weather_at(client.world(), point).unwrap();
            for (i, (s, c)) in theirs.values().iter().zip(ours.values()).enumerate() {
                // Degrees, metres a second and per-minute rates as a fraction of a range, as
                // the global fields are held above.
                let (difference, scale) = match i {
                    5 => (((c - s + 180.0).rem_euclid(360.0) - 180.0).abs(), 360.0),
                    3 | 6 => ((c - s).abs(), 40.0),
                    8 => ((c - s).abs(), 60.0),
                    _ => ((c - s).abs(), 1.0),
                };
                assert!(
                    difference / scale <= UNIT_TOLERANCE,
                    "{when}: the field at ({x}, {z}) differs in value {i}: {s} against {c}"
                );
            }
        }
    }
}

/// Phase 53b: a client joining a loopback session twenty seconds into a storm over a weather
/// map is under the server's storm cells, inside its volumes and at its forecast's place as
/// soon as the first weather message lands, and stays there through the next twenty seconds,
/// while the server's forecast spawns storms and draws its slots. The client's own copy of the
/// forecast keeps time but spawns nothing: every storm it has is the server's, by id.
#[test]
fn a_client_joining_mid_storm_converges_on_the_storm_cells_volumes_and_forecast() {
    let dir = assets("map", MAP_LEVEL);
    std::fs::write(dir.join("days.forecast.ron"), FORECAST).unwrap();
    let hub = LoopbackHub::with_seed(21);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    step(&mut [&mut server], 1_200);
    assert!(
        map(&server).storms.len() >= 2,
        "the scene's storm and the forecast's are out: {:?}",
        map(&server).storms
    );
    start_client(client.world_mut(), hub.client_with_conditions(CONDITIONS)).unwrap();
    let messages = |client: &Simulation| {
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .stats
            .weather_messages
    };
    // Up to the first message.
    let mut frames = 0;
    while messages(&client) == 0 {
        step(&mut [&mut server, &mut client], 1);
        frames += 1;
        assert!(frames < 600, "the welcome brought the weather");
    }
    assert_maps_agree(&server, &client, "on the first message");

    // Twenty seconds more, over the beat, through the forecast's next draws.
    let slot_before = map(&server).forecast.as_ref().unwrap().slot;
    let storms_seen: std::collections::BTreeSet<u64> =
        map(&server).storms.iter().map(|s| s.id).collect();
    let mut new_storms = std::collections::BTreeSet::new();
    let mut checked = 0;
    let mut last = messages(&client);
    let mut steady = (None, 0);
    for frame in 0..1_200 {
        step(&mut [&mut server, &mut client], 1);
        new_storms.extend(
            map(&server)
                .storms
                .iter()
                .map(|s| s.id)
                .filter(|id| !storms_seen.contains(id)),
        );
        // On every frame a message landed: between messages the client is on its own
        // arithmetic, which holds for the storms and the forecast's clock but not for a storm
        // the server spawned a tick ago, so the check is made where the message carries it.
        // A storm spawned on the server after the message left is the one thing that may
        // still be missing; the frames where that happens are skipped rather than asserted.
        let progress = map(&server)
            .forecast
            .as_ref()
            .map(|f| (f.entries_done, f.storms_done, f.slot));
        if progress != steady.0 {
            steady = (progress, frame);
        }
        let now = messages(&client);
        if now != last {
            last = now;
            // Twenty frames is more than the 150 ms trip and a resend after a loss.
            let settled = frame >= steady.1 + 20;
            if settled && map(&server).storms.len() == map(&client).storms.len() {
                assert_maps_agree(&server, &client, &format!("frame {frame}"));
                checked += 1;
            }
        }
    }
    assert!(
        checked >= 15,
        "the maps were compared on {checked} messages"
    );
    assert_ne!(
        map(&server).forecast.as_ref().unwrap().slot,
        slot_before,
        "the forecast drew a new slot while the client watched"
    );
    assert!(
        !new_storms.is_empty(),
        "the server spawned a storm while the client was in the game"
    );
}
