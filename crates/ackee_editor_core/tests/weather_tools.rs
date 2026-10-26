//! Phase 53h: the weather map over the viewport and the forecast timeline that scrubs. The
//! overlay shows the cold volume's snow and the storm's rain where they are and the storm's
//! track downwind; the timeline lists the forecast's presets and storms by the hour; scrubbing
//! puts the world's weather where the forecast would have it, and back again, without touching
//! the scene.

use std::path::PathBuf;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;
use ackee_engine::scene::format::PrecipitationKindDesc;
use ackee_engine::weather_map::ForecastStop;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const LEVEL: &str = r#"(
    environment: (
        seed: 4,
        weather: Some((
            time_of_day: 6.0,
            day_length: 240.0,
            advance_time: true,
            temperature: 8.0,
            wind: (direction: 90.0, speed: 10.0),
            forecast: Some("days.forecast.ron"),
        )),
    ),
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (name: Some("Peak"), transform: (translation: (300.0, 0.0, 0.0)),
         weather_volume: Some((
             shape: Box(half_extents: (100.0, 200.0, 400.0)),
             falloff: 0.0,
             weather: (temperature: Some(-8.0), precipitation: Some(0.7), kind: Some(Auto)),
         ))),
        (name: Some("Squall"), transform: (translation: (-300.0, 0.0, 0.0)),
         storm_cell: Some((radius: 150.0, precipitation: 1.0, grow: 10.0, hold: 200.0,
                           decay: 30.0, drift: 1.0))),
    ],
)"#;

/// Clear at six, a storm at noon and one storm cell at three in the afternoon.
const FORECAST: &str = r#"(
    entries: [(hour: 6.0, preset: "clear"), (hour: 12.0, preset: "storm", transition: Some(60.0))],
    storms: [(hour: 15.0, at: (-800.0, 100.0), cell: (radius: 400.0, hold: 600.0))],
)"#;

fn editor(name: &str) -> Editor {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("days.forecast.ron"), FORECAST).unwrap();
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_overlay_shows_the_snowy_peak_the_storm_and_where_the_storm_is_going() {
    let editor = editor("weather_overlay");
    let overlay = editor
        .weather_overlay([0.0, 0.0], 1000.0, 10, 0.0)
        .expect("a scene with weather has a map");
    assert_eq!(overlay.cells.len(), 100);
    assert_eq!(overlay.cell, 100.0);
    let at = |x: f32, z: f32| {
        overlay
            .cells
            .iter()
            .find(|c| {
                (c.corner[0]..c.corner[0] + overlay.cell).contains(&x)
                    && (c.corner[1]..c.corner[1] + overlay.cell).contains(&z)
            })
            .copied()
            .unwrap()
    };
    let peak = at(300.0, 0.0);
    assert_eq!(peak.kind, PrecipitationKindDesc::Snow, "{peak:?}");
    assert!((peak.precipitation - 0.7).abs() < 1e-4);
    assert!(peak.temperature < 0.0);
    let squall = at(-300.0, 0.0);
    assert!(
        squall.precipitation > 0.5,
        "rain under the storm, the cell's centre 70 m from its heart: {squall:?}"
    );
    let clear = at(0.0, 400.0);
    assert_eq!(clear.precipitation, 0.0);
    assert_eq!(overlay.volumes.len(), 1);
    assert_eq!(overlay.storms.len(), 1);
    let storm = &overlay.storms[0];
    assert_eq!(storm.at, [-300.0, 0.0]);
    assert_eq!(storm.strength, 1.0, "drawn at full strength while editing");
    // Wind to the east: the track heads east, thirty seconds a point.
    assert!(storm.track.len() > 5);
    let next = storm.track[1];
    assert!(next[0] > -300.0 + 30.0 && next[1].abs() < 20.0, "{next:?}");
    assert!(storm.track.windows(2).all(|p| p[1][0] > p[0][0]));
    // No weather, no overlay.
    let dir = root().join("target/ackee-test-scratch/editor/weather_none");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), "(entities: [])").unwrap();
    let bare = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(bare.weather_overlay([0.0, 0.0], 100.0, 4, 0.0).is_none());
    assert!(bare.forecast_timeline(24.0).is_none());
}

#[test]
fn the_forecast_lays_out_by_the_hour_and_scrubs_and_comes_back() {
    let mut editor = editor("forecast_timeline");
    let timeline = editor.forecast_timeline(24.0).expect("a forecast");
    assert_eq!(timeline.path, "days.forecast.ron");
    assert!((timeline.start - 6.0).abs() < 1e-6, "{}", timeline.start);
    // Noon's storm preset six hours in, and the storm cell nine hours in.
    let preset = timeline
        .stops
        .iter()
        .find_map(|s| match s {
            ForecastStop::Preset { hours, name } => Some((*hours, name.clone())),
            _ => None,
        })
        .expect("the noon preset");
    assert_eq!(preset.1, "storm");
    assert!((preset.0 - 6.0).abs() < 0.01, "{preset:?}");
    let storm = timeline
        .stops
        .iter()
        .find_map(|s| match s {
            ForecastStop::Storm {
                hours, at, radius, ..
            } => Some((*hours, *at, *radius)),
            _ => None,
        })
        .expect("the afternoon storm");
    assert!((storm.0 - 9.0).abs() < 0.01, "{storm:?}");
    assert_eq!(storm.1, [-800.0, 100.0]);
    assert_eq!(storm.2, 400.0);

    let before = editor.weather().unwrap().clone();
    let document = editor.document().clone();
    // Ten hours on: a storm preset, the clock at four in the afternoon, the forecast's storm
    // out and drifting east.
    editor.scrub_forecast(10.0).unwrap();
    assert_eq!(editor.forecast_scrub(), Some(10.0));
    let weather = editor.weather().unwrap();
    assert!(
        (weather.time_of_day - 16.0).abs() < 1e-3,
        "{}",
        weather.time_of_day
    );
    assert_eq!(weather.preset_name(), Some("storm"));
    let map = editor
        .world()
        .resource::<ackee_engine::weather_map::WeatherMap>()
        .unwrap();
    let cell = map
        .storms
        .iter()
        .find(|s| s.desc.radius == 400.0)
        .expect("the forecast's storm is out");
    assert!(
        cell.position[0] > -800.0,
        "it has drifted east: {:?}",
        cell.position
    );
    // The overlay draws the scrubbed hour.
    let overlay = editor.weather_overlay([0.0, 0.0], 4000.0, 8, 0.0).unwrap();
    assert!(overlay.storms.iter().any(|s| s.radius == 400.0));
    // Scrubbing back and forth is the same look at the same hour.
    editor.scrub_forecast(2.0).unwrap();
    editor.scrub_forecast(10.0).unwrap();
    assert_eq!(editor.weather().unwrap().preset_name(), Some("storm"));
    // And back to now: the weather as it was, the scene untouched.
    editor.end_forecast_scrub();
    assert_eq!(editor.forecast_scrub(), None);
    assert_eq!(editor.weather().unwrap(), &before);
    assert_eq!(editor.document(), &document);
}
