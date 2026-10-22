//! The ABI 1.15 weather scenario, run identically from the Rust and C++ probes.
//!
//! The host's weather calls go through a [`WeatherApi`](ackee_script_host::WeatherApi) the
//! engine installs, for the reason the character calls go through a `CharacterApi`: the
//! `Weather` resource, the solar clock and the audio request queue all live in `ackee_engine`,
//! which depends on this crate. That implementation is the one a real game gets, installed by
//! the same `ackee_engine::character_api::install` every host in the engine goes through, so
//! this scenario exercises the engine's own bridge rather than a copy of it; the engine is a
//! dev-dependency here, which Cargo allows because it is a cycle only in the test build.
//!
//! Everything is headless and nothing here needs a GPU or a sound card: the audio resource is
//! `Audio::silent()`, which records what it was asked to play without opening a device, which
//! is what a `--simulate` run uses too.

#![allow(dead_code)]

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_engine::audio::Audio;
use ackee_engine::game::GameAssets;
use ackee_engine::weather::{
    LightningStrike, Weather, WeatherEvents, WeatherField, update_weather_events,
};
use ackee_reflect::PropertyValue;
use ackee_scene::format::WeatherDesc;
use ackee_scene::{AudioRequest, EngineRequests};
use ackee_script_host::ScriptHost;

/// A world with weather at half past six on the longest day, a silent audio device and the
/// request queue every audio change goes through.
///
/// The asset root is the workspace, so a bare preset name finds `content/weather/*.weather.ron`
/// the way a game's does.
fn add_weather(world: &mut World) {
    let desc = WeatherDesc {
        time_of_day: 18.5,
        day_length: 600.0,
        latitude: 51.5,
        date: 172,
        cloud_cover: 0.4,
        temperature: 12.0,
        ..WeatherDesc::default()
    };
    let root = super::workspace_root();
    ackee_engine::weather::insert_weather(world, &desc, 7, &root);
    world.insert_resource(GameAssets {
        root: root.clone(),
        scene: root.join("level.ron"),
        save_dir: root.join("target/ackee-test-scratch/abi-1-15-saves"),
    });
    world.insert_resource(EngineRequests::default());
    world.insert_resource(Audio::silent());
}

/// Drives every ABI 1.15 call from `type_name`, in whichever language it is written, and
/// checks what the engine did. Both probes must report the same numbers.
pub fn check_weather(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    add_weather(world);
    ackee_engine::character_api::install(host);
    let entity = world.spawn_bundle(ackee_scene::Transform::default());
    host.add_script(world, entity, type_name).unwrap();

    let call = |host: &mut ScriptHost, world: &mut World, name: &str, args: &[PropertyValue]| {
        host.call_function(world, entity, type_name, name, args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let float = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::F32(v) => v,
        other => panic!("expected an f32 from {name}, got {other:?}"),
    };
    let count = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::I32(v) => v,
        other => panic!("expected an i32 from {name}, got {other:?}"),
    };
    let flag = |host: &ScriptHost, world: &World, name: &str| {
        matches!(get(host, world, name), PropertyValue::Bool(true))
    };

    // ----- Reading -------------------------------------------------------------------------
    call(host, world, "read", &[]);
    assert_eq!(float(host, world, "cloud"), 0.4, "{type_name}: a field");
    assert_eq!(float(host, world, "temperature"), 12.0, "{type_name}");
    assert_eq!(float(host, world, "hours"), 18.5, "{type_name}: the clock");
    assert_eq!(count(host, world, "date"), 172, "{type_name}: the date");
    assert!(!flag(host, world, "snowing"), "{type_name}: rain, not snow");
    // Half past six on the longest day at 51.5 degrees north: the sun is up and in the
    // north-west, which the probe reports as a vector rather than as a bearing.
    let sun = Vec3::new(
        float(host, world, "sun_x"),
        float(host, world, "sun_y"),
        float(host, world, "sun_z"),
    );
    assert!(sun.y > 0.0, "{type_name}: the sun is up: {sun}");
    assert!((sun.length() - 1.0).abs() < 1e-4, "{type_name}: {sun}");
    assert!(
        (sun - world.resource::<Weather>().unwrap().sun_direction()).length() < 1e-5,
        "{type_name}: the ABI's sun is the engine's"
    );

    // ----- Setting the whole state -----------------------------------------------------------
    call(host, world, "brew", &[PropertyValue::F32(60.0)]);
    assert!(
        flag(host, world, "set_ok"),
        "{type_name}: the storm was set"
    );
    assert!(
        flag(host, world, "refused"),
        "{type_name}: a NaN field and a preset that is not there are both refused"
    );
    {
        let weather = world.resource::<Weather>().unwrap();
        assert_eq!(weather.target(WeatherField::WindSpeed), 18.0, "{type_name}");
        assert_eq!(weather.target(WeatherField::CloudCover), 1.0, "{type_name}");
        assert_eq!(
            weather.target(WeatherField::Temperature),
            12.0,
            "{type_name}: the NaN set nothing at all, not half of it"
        );
        // Targets, not values: sixty seconds is sixty seconds on both machines.
        assert_eq!(weather.wind_speed(), 0.0, "{type_name}: nothing jumped");
        assert_eq!(
            weather.transition(WeatherField::WindSpeed).duration(),
            60.0,
            "{type_name}"
        );
    }

    // ----- Presets and the clock -------------------------------------------------------------
    call(
        host,
        world,
        "settle",
        &[
            PropertyValue::String("storm".to_owned()),
            PropertyValue::F32(2.25),
        ],
    );
    assert!(flag(host, world, "preset_ok"), "{type_name}: the preset");
    assert!(
        flag(host, world, "clock_ok"),
        "{type_name}: the clock moved"
    );
    {
        let weather = world.resource::<Weather>().unwrap();
        assert_eq!(weather.preset_name(), Some("storm"), "{type_name}");
        assert_eq!(weather.time_of_day, 2.25, "{type_name}");
        // The preset snapped (zero seconds), so its fields are in force rather than on the way.
        assert_eq!(weather.lightning_rate(), 6.0, "{type_name}: storm's rate");
        assert_eq!(weather.wind_speed(), 22.0, "{type_name}: storm's wind");
    }
    call(host, world, "read", &[]);
    assert_eq!(float(host, world, "hours"), 2.25, "{type_name}");
    assert!(
        float(host, world, "sun_y") < 0.0,
        "{type_name}: quarter past two in the morning is night"
    );

    // ----- A client owns none of it ----------------------------------------------------------
    world
        .resource_mut::<Weather>()
        .unwrap()
        .set_authority(false);
    call(host, world, "brew", &[PropertyValue::F32(1.0)]);
    assert!(
        !flag(host, world, "set_ok"),
        "{type_name}: a client is told no rather than corrected a second later"
    );
    call(
        host,
        world,
        "settle",
        &[
            PropertyValue::String("blizzard".to_owned()),
            PropertyValue::F32(9.0),
        ],
    );
    assert!(!flag(host, world, "preset_ok"), "{type_name}: nor a preset");
    assert!(!flag(host, world, "clock_ok"), "{type_name}: nor the clock");
    {
        let weather = world.resource::<Weather>().unwrap();
        assert_eq!(weather.preset_name(), Some("storm"), "{type_name}");
        assert_eq!(weather.time_of_day, 2.25, "{type_name}");
    }
    // Reading is the same on every machine.
    call(host, world, "read", &[]);
    assert_eq!(float(host, world, "hours"), 2.25, "{type_name}");
    world.resource_mut::<Weather>().unwrap().set_authority(true);

    // ----- This step's events, polled --------------------------------------------------------
    // A bolt handed to the weather the way the network hands a client one, and a change of
    // target, are both raised by the events system in the step that follows.
    {
        let weather = world.resource_mut::<Weather>().unwrap();
        weather.set_authority(false);
        weather.receive_strike(LightningStrike {
            tick: 41,
            position: Vec3::new(300.0, 0.0, -400.0),
            seed: 0x1234_5678,
        });
        weather.set_target(WeatherField::FogDensity, 0.2, 5.0);
        weather.advance(1.0 / 60.0, 42, Vec3::ZERO);
    }
    update_weather_events(world);
    assert_eq!(
        world.resource::<WeatherEvents>().unwrap().len(),
        2,
        "{type_name}: a change and a bolt"
    );
    call(host, world, "watch_sky", &[]);
    assert_eq!(count(host, world, "changes"), 1, "{type_name}");
    assert_eq!(count(host, world, "strikes"), 1, "{type_name}");
    assert_eq!(
        float(host, world, "nearest_strike"),
        500.0,
        "{type_name}: 300 east and 400 north of the camera at the origin"
    );
    assert_eq!(
        count(host, world, "strike_tick"),
        41,
        "{type_name}: the tick the weather decided on it, not the one it fired on"
    );
    // Reading takes nothing away: a second component polling the same step sees the same two.
    call(host, world, "watch_sky", &[]);
    assert_eq!(count(host, world, "strikes"), 2, "{type_name}");
    world.resource_mut::<Weather>().unwrap().set_authority(true);

    // ----- Loops -----------------------------------------------------------------------------
    call(host, world, "listen", &[]);
    assert!(flag(host, world, "loop_started"), "{type_name}");
    let handle = count(host, world, "loop_handle");
    assert!(handle > 0, "{type_name}: a handle straight away");
    let requests = &world.resource::<EngineRequests>().unwrap().audio;
    assert_eq!(requests.len(), 3, "{type_name}: start, volume, stop");
    assert!(
        matches!(
            &requests[0],
            AudioRequest::Loop { handle: h, path, volume, .. }
                if *h == handle as u32 && path == "wind.wav" && *volume == 0.4
        ),
        "{type_name}: {:?}",
        requests[0]
    );
    assert!(
        matches!(&requests[1], AudioRequest::Volume { handle: h, volume } if *h == handle as u32 && *volume == 0.9),
        "{type_name}: {:?}",
        requests[1]
    );
    assert!(
        matches!(&requests[2], AudioRequest::Stop { handle: h, seconds } if *h == handle as u32 && *seconds == 1.5),
        "{type_name}: {:?}",
        requests[2]
    );

    // ----- A scene with no weather -----------------------------------------------------------
    world.remove_resource::<Weather>();
    call(host, world, "read", &[]);
    assert_eq!(float(host, world, "hours"), 0.0, "{type_name}");
    assert_eq!(float(host, world, "cloud"), 0.0, "{type_name}");
    assert_eq!(float(host, world, "sun_y"), 0.0, "{type_name}");
    call(host, world, "brew", &[PropertyValue::F32(1.0)]);
    assert!(
        !flag(host, world, "set_ok"),
        "{type_name}: nothing to set in a scene with no weather"
    );
}

/// Drives every ABI 1.36 call from `type_name` (Phase 53): a world with a climate and a cold
/// volume round the origin, then the weather inside and outside it, a storm, the forecast and
/// the season. Both probes must report the same numbers, and the numbers the engine's own
/// `weather_at` gives.
pub fn check_weather_map(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    use ackee_engine::weather_map::{WeatherMap, WeatherVolume, gather_volumes, weather_at};
    use ackee_scene::format::PrecipitationKindDesc;
    use ackee_scene::weather_map::{
        ClimateDesc, WeatherOverrideDesc, WeatherVolumeDesc, WeatherVolumeShapeDesc,
    };
    let desc = WeatherDesc {
        time_of_day: 18.5,
        latitude: 51.5,
        date: 172,
        temperature: 12.0,
        climate: Some(ClimateDesc::default()),
        ..WeatherDesc::default()
    };
    let root = super::workspace_root();
    ackee_engine::weather::insert_weather(world, &desc, 7, &root);
    world.insert_resource(GameAssets {
        root: root.clone(),
        scene: root.join("level.ron"),
        save_dir: root.join("target/ackee-test-scratch/abi-1-36-saves"),
    });
    world.insert_resource(EngineRequests::default());
    world.insert_resource(Audio::silent());
    world.spawn_bundle((
        ackee_scene::Transform::default(),
        WeatherVolume(WeatherVolumeDesc {
            shape: WeatherVolumeShapeDesc::Sphere { radius: 100.0 },
            falloff: 50.0,
            weather: WeatherOverrideDesc {
                temperature: Some(-5.0),
                precipitation: Some(0.6),
                kind: Some(PrecipitationKindDesc::Auto),
                fog_density: Some(0.02),
                ..Default::default()
            },
            ..Default::default()
        }),
    ));
    let volumes = gather_volumes(world);
    world.resource_mut::<WeatherMap>().unwrap().volumes = volumes;
    ackee_engine::character_api::install(host);
    let entity = world.spawn_bundle(ackee_scene::Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "forecast", &[])
        .unwrap_or_else(|error| panic!("{type_name}.forecast: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let inside = weather_at(world, Vec3::new(0.0, 10.0, 0.0)).unwrap();
    let outside = weather_at(world, Vec3::new(500.0, 10.0, 0.0)).unwrap();
    assert_eq!(
        get("inside_temperature"),
        PropertyValue::F32(inside.temperature),
        "{type_name}"
    );
    assert_eq!(
        get("inside_kind"),
        PropertyValue::I32(1),
        "{type_name}: snow at -5"
    );
    assert_eq!(
        get("visibility"),
        PropertyValue::F32(inside.visibility()),
        "{type_name}"
    );
    assert_eq!(
        get("outside_temperature"),
        PropertyValue::F32(outside.temperature),
        "{type_name}"
    );
    assert!(
        outside.temperature > 10.0,
        "the climate warms a June evening: {outside:?}"
    );
    assert_eq!(get("storm_id"), PropertyValue::I32(1), "{type_name}");
    assert_eq!(get("storms"), PropertyValue::I32(1), "{type_name}");
    assert_eq!(get("storm_x"), PropertyValue::F32(-200.0), "{type_name}");
    assert_eq!(
        get("forecast_stopped"),
        PropertyValue::Bool(true),
        "{type_name}"
    );
    assert_eq!(
        get("forecast_missing"),
        PropertyValue::Bool(true),
        "{type_name}"
    );
    assert_eq!(
        get("season"),
        PropertyValue::I32(1),
        "{type_name}: midsummer"
    );
}
