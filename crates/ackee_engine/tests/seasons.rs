//! The seasons sample, held to what it promises: a clock that runs a whole day in twenty-four
//! seconds, a forecast that walks from clear through a storm to snow, a walk whose footsteps
//! follow the ground, a character who flinches at the near bolts, and a report that carries the
//! weather, the surface grid and the ambience loops so that `ackee parity` has something to
//! compare. Its `[audio]` is set up as the player sets it up, so the hut muffles the footsteps
//! behind it and the thunder ducks the beds, both in the report (Phase 40).
//!
//! Builds `samples/seasons_rust` and simulates `samples/seasons_assets` without a GPU. The run
//! is stepped rather than handed to `run_simulation`, because most of what is checked here is
//! true of a few frames out of eighteen hundred. `ackee parity` and
//! `crates/ackee_engine/tests/parity.rs` check the C++ half against this one.

mod support;

use std::path::PathBuf;
use std::sync::OnceLock;

use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::weather::Weather;

/// The whole replay, at 60 Hz: thirty seconds, which at a day of twenty-four is a day and a
/// quarter.
const FRAMES: u64 = 1800;

fn assets() -> PathBuf {
    support::root().join("samples/seasons_assets")
}

/// Everything the tests below look at, gathered in one stepped run.
#[derive(Debug, Default)]
struct Observed {
    /// The time of day at the first frame, at the frame the run is half way through, and at the
    /// last, in hours.
    hour_first: f32,
    hour_middle: f32,
    hour_last: f32,
    /// How many times the sun crossed the horizon, either way.
    horizon_crossings: u32,
    /// The forecast index seen at each frame, in the order they were first seen.
    forecast: Vec<u32>,
    /// The frame each forecast step was first seen at.
    forecast_frames: Vec<u64>,
    /// The highest the cloud cover, the rain, the wetness and the snow cover got.
    cloud_peak: f32,
    rain_peak: f32,
    wetness_peak: f32,
    snow_peak: f32,
    /// The hardest the wind blew, in metres a second.
    wind_peak: f32,
    /// How many bolts the weather scheduled, and how many of them Isla flinched at.
    bolts: u32,
    /// The largest flinch seen, and the frame it was at.
    flinch_peak: f32,
    flinch_frame: u64,
    /// The weather hash at the frame the parity screenshot is taken, which is the one number
    /// that says the two languages are in the same storm.
    weather_at_parity: Option<u64>,
    /// Where Isla was at that frame, and which of the five the forecast had reached.
    isla_at_parity: Vec3,
    forecast_at_parity: u32,
    /// At the end of the storm (Phase 53): the deepest snow on the high ground, the deepest on
    /// the shore by the hut, and how wet that shore is.
    hill_snow: f32,
    shore_snow: f32,
    shore_wetness: f32,
    /// Where the squall line's centre was each frame it lived, and how much of it was over
    /// the middle of the island then.
    squall: Vec<([f32; 2], f32)>,
    report: GameReport,
}

/// The frame the storm preset ends at: sixteen seconds in, as `Forecast` has it.
const END_OF_STORM: u64 = 16 * 60;

/// Ground at least this high is the island's high ground, under the `Hilltop` volume.
const HIGH_GROUND: f32 = 18.0;

/// The shore in front of the hut, on the beach the walk crosses.
const SHORE: (f32, f32) = (-6.0, 164.0);

fn observed() -> &'static Observed {
    static ONCE: OnceLock<Observed> = OnceLock::new();
    ONCE.get_or_init(run)
}

/// The frame `samples/parity.toml` takes the seasons screenshot at.
const PARITY_FRAME: u64 = 405;

fn run() -> Observed {
    let dir = support::scratch("seasons", "stepped");
    let assets = assets();
    let mut app = App::new();
    app.load_module(support::rust_module("seasons_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: dir,
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    let project = ackee_project::Project::load(&support::root().join("samples/seasons_rust"))
        .expect("the seasons project");
    ackee_engine::audio::configure_mix(app.world_mut(), &project.manifest.audio)
        .expect("its [audio] mix");
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    let mut game = app.into_simulation().unwrap();

    let mut out = Observed::default();
    let mut above = None;
    for frame in 0..FRAMES {
        game.step().unwrap();
        let world = game.world();
        let weather = world
            .resource::<Weather>()
            .expect("the scene has an `environment.weather` section");

        let hour = weather.time_of_day;
        if frame == 0 {
            out.hour_first = hour;
        }
        if frame == FRAMES / 2 {
            out.hour_middle = hour;
        }
        out.hour_last = hour;

        // The sun's own height, from the model rather than from the light: the light is turned
        // by the same number and fading it at the horizon would blur the crossing.
        let up = weather.sun_direction().y > 0.0;
        if above.is_some_and(|was| was != up) {
            out.horizon_crossings += 1;
        }
        above = Some(up);

        out.cloud_peak = out.cloud_peak.max(weather.cloud_cover());
        out.rain_peak = out.rain_peak.max(weather.precipitation_intensity());
        out.wetness_peak = out.wetness_peak.max(weather.wetness());
        out.snow_peak = out.snow_peak.max(weather.snow_cover());
        out.wind_peak = out.wind_peak.max(weather.wind_speed());
        out.bolts += weather.strikes.len() as u32;

        let step = global(world, "forecast") as u32;
        if out.forecast.last() != Some(&step) {
            out.forecast.push(step);
            out.forecast_frames.push(frame);
        }
        let flinch = global(world, "flinch") as f32;
        if flinch > out.flinch_peak {
            out.flinch_peak = flinch;
            out.flinch_frame = frame;
        }

        if let Some(map) = world.resource::<ackee_engine::weather_map::WeatherMap>()
            && let Some(squall) = map.storms.first()
        {
            out.squall.push((squall.position, squall.weight(0.0, 0.0)));
        }
        if frame + 1 == END_OF_STORM {
            let grid = world
                .resource::<ackee_engine::surface::SurfaceGrid>()
                .expect("the scene's surface grid");
            // Every 8 m of the window, the deepest snow on ground at least `HIGH_GROUND` up.
            let [x0, z0] = grid.origin();
            let mut hill = 0.0f32;
            for i in 0..64 {
                for j in 0..64 {
                    let (x, z) = (x0 + 4.0 + 8.0 * i as f32, z0 + 4.0 + 8.0 * j as f32);
                    if grid
                        .ground_height_at(x, z)
                        .is_some_and(|h| h >= HIGH_GROUND)
                    {
                        hill = hill.max(grid.snow_depth_at(x, z));
                    }
                }
            }
            out.hill_snow = hill;
            out.shore_snow = grid.snow_depth_at(SHORE.0, SHORE.1);
            out.shore_wetness = grid.wetness_at(SHORE.0, SHORE.1);
        }
        if frame + 1 == PARITY_FRAME {
            out.weather_at_parity = Some(weather.hash());
            out.isla_at_parity = world
                .get::<Transform>(support::named(world, "Isla"))
                .map(|t| t.translation)
                .unwrap_or_default();
            out.forecast_at_parity = step;
        }
    }
    out.report = GameReport::capture(game.world());
    out
}

fn global(world: &World, name: &str) -> f64 {
    world
        .resource::<ackee_engine::scene::Globals>()
        .and_then(|globals| globals.0.get(name).copied())
        .unwrap_or_default()
}

/// How many times a footstep on one surface was played: a positional one-shot at her feet,
/// `spatial <handle> once sfx sounds/step_<ground>.wav 0.7 at ...`.
fn steps_on(report: &GameReport, ground: &str) -> usize {
    let file = format!(" once sfx sounds/step_{ground}.wav 0.7 at ");
    report.sounds.iter().filter(|s| s.contains(&file)).count()
}

#[test]
fn the_clock_runs_a_day_and_a_quarter_and_the_sun_goes_round_with_it() {
    let observed = observed();
    // The scene opens at six and the day is twenty-four seconds long, so the clock gains an hour
    // a second: fifteen seconds in it is nine in the evening, and thirty seconds in it is noon
    // the next day.
    assert!(
        (observed.hour_first - 6.0).abs() < 0.1,
        "the day opens at six: {}",
        observed.hour_first
    );
    assert!(
        (observed.hour_middle - 21.0).abs() < 0.15,
        "fifteen seconds in it is nine at night: {}",
        observed.hour_middle
    );
    assert!(
        (observed.hour_last - 12.0).abs() < 0.15,
        "thirty seconds in it is noon the next day: {}",
        observed.hour_last
    );
    // Down once and up once: a sunset and a sunrise inside one run, which is the whole reason
    // the sample runs the clock at sixty times.
    assert_eq!(
        observed.horizon_crossings, 2,
        "the sun sets and rises once each"
    );
}

#[test]
fn the_forecast_walks_from_clear_through_the_storm_to_snow() {
    let observed = observed();
    assert_eq!(
        observed.forecast,
        vec![0, 1, 2, 3, 4],
        "the five steps in order, at frames {:?}",
        observed.forecast_frames
    );
    // The times in `samples/seasons_rust/src/lib.rs`: rain at two seconds, the storm at six,
    // clearing at sixteen, snow at twenty-one. A frame either way is the tick the comparison
    // lands on.
    for (step, second) in [(1usize, 2.0f64), (2, 6.0), (3, 16.0), (4, 21.0)] {
        let frame = observed.forecast_frames[step] as f64;
        assert!(
            (frame - second * 60.0).abs() <= 2.0,
            "step {step} is at {second} s, not frame {frame}"
        );
    }

    // And each state actually arrived: the storm's sky, its rain and its wind, and the
    // blizzard's cover.
    assert!(observed.cloud_peak > 0.95, "{}", observed.cloud_peak);
    assert!(observed.rain_peak > 0.85, "{}", observed.rain_peak);
    assert!(observed.wetness_peak > 0.9, "{}", observed.wetness_peak);
    assert!(observed.wind_peak > 20.0, "{}", observed.wind_peak);
    assert!(
        observed.snow_peak > 0.5,
        "the snow settles by the end: {}",
        observed.snow_peak
    );
}

#[test]
fn the_storm_strikes_and_isla_flinches() {
    let observed = observed();
    assert!(
        observed.bolts >= 3,
        "the storm the sample asks for strikes more than once: {} bolts",
        observed.bolts
    );
    assert!(
        observed.report.globals["strikes"] >= 1.0,
        "at least one of them came down inside three hundred metres of her: {}",
        observed.report.globals["strikes"]
    );
    assert!(
        observed.flinch_peak > 0.9,
        "a near bolt takes the flinch to one: {} at frame {}",
        observed.flinch_peak,
        observed.flinch_frame
    );
}

#[test]
fn every_footstep_is_in_the_voice_of_what_is_underfoot() {
    let observed = observed();
    let report = &observed.report;
    let total: usize = ["sand", "grass", "wood", "snow"]
        .iter()
        .map(|ground| steps_on(report, ground))
        .sum();
    eprintln!(
        "{total} footsteps: {} on grass, {} on sand, {} on the pier, {} in snow",
        steps_on(report, "grass"),
        steps_on(report, "sand"),
        steps_on(report, "wood"),
        steps_on(report, "snow"),
    );
    assert_eq!(
        report.globals["steps"], total as f64,
        "every step the walker counted is a sound in the report"
    );
    for ground in ["grass", "sand", "wood", "snow"] {
        assert!(
            steps_on(report, ground) > 0,
            "the walk crosses {ground} at some point"
        );
    }
}

#[test]
fn the_beds_are_started_and_driven_from_the_weather() {
    let observed = observed();
    let loops: Vec<&String> = observed
        .report
        .sounds
        .iter()
        .filter(|line| line.starts_with("loop "))
        .collect();
    // The beds are sound containers that loop (Phase 40d): each starts as a `container` line
    // and is then driven by its `loop` volume lines like any loop.
    let containers: Vec<&String> = observed
        .report
        .sounds
        .iter()
        .filter(|line| line.starts_with("container "))
        .collect();
    let started: Vec<&&String> = loops
        .iter()
        .filter(|line| line.contains(" start "))
        .chain(containers.iter())
        .collect();
    assert_eq!(
        started.len(),
        3,
        "the wind, the rain and the snow, each started once: {loops:?}"
    );
    for bed in ["wind_bed.wav", "rain_bed.wav", "snow_bed.wav"] {
        assert!(
            started.iter().any(|line| line.contains(bed)),
            "{bed} is one of the beds the day starts: {started:?}"
        );
    }
    // All three are started silent and driven by the weather, so each has to have been turned up
    // and down again over the day. Quantized to sixteenths by `DayCycle`, so this is tens of
    // lines rather than one a tick.
    let volumes = loops
        .iter()
        .filter(|line| line.contains(" volume "))
        .count();
    assert!(
        (4..200).contains(&volumes),
        "the beds follow the weather without writing a line a tick: {volumes} volume changes"
    );
    // And the snow bed is the blizzard's: nothing before the last five seconds falls as snow, so
    // a line of its own above silence is the blizzard being heard rather than only drawn.
    let snow = handle_of(&started, "snow_bed.wav");
    let loudest = loops
        .iter()
        .filter_map(|line| volume_of(line, &snow))
        .fold(0.0f32, f32::max);
    assert!(
        loudest > 0.0,
        "the blizzard drives the snow bed above silence: {loops:?}"
    );
}

/// The handle the report gave the loop started from `file`, out of its
/// `loop <handle> start <bus> <path> <volume>` line.
fn handle_of(started: &[&&String], file: &str) -> String {
    started
        .iter()
        .find(|line| line.contains(file))
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("{file} is never started: {started:?}"))
        .to_owned()
}

/// The level a `loop <handle> volume <level>` line sends `handle` to, if that is what it is.
fn volume_of(line: &str, handle: &str) -> Option<f32> {
    let mut parts = line.split_whitespace();
    let mine = parts.next() == Some("loop")
        && parts.next() == Some(handle)
        && parts.next() == Some("volume");
    mine.then(|| parts.next().and_then(|level| level.parse().ok()))
        .flatten()
}

#[test]
fn the_report_carries_the_weather_the_surface_and_her_pose() {
    let observed = observed();
    let report = &observed.report;
    assert!(
        report.weather.is_some(),
        "a scene with weather reports its hash"
    );
    assert!(
        report.surface.is_some(),
        "and the surface grid under it: {report:?}"
    );
    assert!(
        report.poses.contains_key("Isla"),
        "a graph and a rig put her final pose in the report: {:?}",
        report.poses.keys().collect::<Vec<_>>()
    );
    assert!(
        report.hair.contains_key("Isla/Isla.bob"),
        "the bob is simulated on the CPU and hashed: {:?}",
        report.hair.keys().collect::<Vec<_>>()
    );
    assert!(
        report.cloth.contains_key("Isla/skirt"),
        "and the skirt: {:?}",
        report.cloth.keys().collect::<Vec<_>>()
    );
    // The JSON a parity run compares has to name all of it.
    let json = report.to_json();
    for field in ["\"weather\"", "\"surface\"", "\"hair\"", "\"cloth\""] {
        assert!(json.contains(field), "the report's JSON has {field}");
    }
}

#[test]
fn the_parity_frame_is_in_the_storm_with_isla_on_the_pier() {
    let observed = observed();
    assert!(
        observed.weather_at_parity.is_some(),
        "the weather is hashable at the frame parity compares"
    );
    // `samples/parity.toml` says the screenshot shows the storm with Isla out on the planks.
    // The pier runs from z = 166 to z = 186 at x = 5.2, a metre and a bit wide.
    let at = observed.isla_at_parity;
    assert!(
        (at.x - 5.2).abs() < 1.5 && (166.0..=186.0).contains(&at.z),
        "at frame {PARITY_FRAME} she is on the pier, not at {at:?}"
    );
    // And the forecast is the storm: two, of the five. The frame is a caption in
    // `samples/parity.toml` as much as a picture, and a caption that says STORM over a shower
    // is how a parity frame quietly stops being the frame it was chosen for.
    assert_eq!(
        observed.forecast_at_parity, 2,
        "frame {PARITY_FRAME} is in the storm"
    );
}

/// Two runs of the same scene write the same report, which is what makes the weather, the
/// surface grid, the hair and the cloth comparable at all. `ackee parity` says the same of C++
/// against Rust and of a packaged build against a loose one.
#[test]
fn two_runs_write_the_same_report() {
    let assets = assets();
    let reports: Vec<String> = ["first", "second"]
        .iter()
        .map(|name| {
            let dir = support::scratch("seasons", name);
            support::simulate(
                &support::rust_module("seasons_rust"),
                &assets,
                InputRecording::default(),
                600,
                &dir,
            )
            .to_json()
        })
        .collect();
    assert_eq!(reports[0], reports[1]);
}

/// Phase 40's occlusion and ducking, acting in the sample: the hut's walls muffle the footsteps
/// she takes on its far side from the camera and let the others go, and the thunder ducks the
/// beds; every turn of either is a report line with its frame, so parity compares them.
#[test]
fn the_hut_muffles_her_steps_and_the_thunder_ducks_the_beds() {
    let observed = observed();
    let lines = &observed.report.sounds;
    let occluded: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("occlusion ") && line.contains(" 1 frame "))
        .collect();
    eprintln!("{} steps muffled: {occluded:?}", occluded.len());
    assert!(!occluded.is_empty(), "some steps are behind the hut");
    // Each muffled sound is one of her footsteps.
    for line in &occluded {
        let handle = line.split(' ').nth(1).unwrap();
        let started = format!("spatial {handle} once sfx sounds/step_");
        assert!(
            lines.iter().any(|l| l.starts_with(&started)),
            "{line} is a footstep"
        );
    }
    let total: usize = ["sand", "grass", "wood", "snow"]
        .iter()
        .map(|ground| steps_on(&observed.report, ground))
        .sum();
    assert!(
        occluded.len() < total,
        "and the others are heard in the clear"
    );
    let ducks: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("duck ambience "))
        .collect();
    eprintln!("{} duck lines: {ducks:?}", ducks.len());
    assert!(
        ducks.iter().any(|line| line.starts_with("duck ambience -")),
        "something on the effects bus ducks the beds"
    );
}

/// Phase 53's "Done when": a hill that snows while the shore rains. The `Hilltop` volume makes
/// the high ground cold; the surface grid samples the weather at each cell's own ground, so by
/// the end of the storm snow lies up there while the shore by the hut is soaked and bare.
#[test]
fn the_hill_snows_while_the_shore_rains() {
    let observed = observed();
    assert!(
        observed.hill_snow > 0.02,
        "snow on the high ground: {} m",
        observed.hill_snow
    );
    assert_eq!(observed.shore_snow, 0.0, "none on the shore");
    assert!(
        observed.shore_wetness > 0.5,
        "which the rain has wet: {}",
        observed.shore_wetness
    );
}

/// Phase 53's "Done when": the squall line crosses the island. It is born upwind, the storm's
/// wind carries it over, and it leaves the other side: the middle of the island is under it
/// for a while, and clear of it before and after.
#[test]
fn the_squall_line_crosses_the_island() {
    let observed = observed();
    let track = &observed.squall;
    assert!(!track.is_empty(), "the squall lives");
    let over: Vec<usize> = (0..track.len()).filter(|&i| track[i].1 > 0.0).collect();
    let (first, last) = (
        *over.first().expect("it reaches the island"),
        *over.last().unwrap(),
    );
    assert!(first > 0, "it starts away from the island");
    assert!(last + 1 < track.len(), "and leaves it again");
    let (start, end) = (track[0].0, track[track.len() - 1].0);
    // From one side of the island to the other: measured along the way from where it was born
    // to the island's middle, it ends past the middle.
    let distance = start[0].hypot(start[1]);
    let towards = [-start[0] / distance, -start[1] / distance];
    let past = end[0] * towards[0] + end[1] * towards[1];
    assert!(past > 0.0, "from {start:?} past the middle to {end:?}");
}
