//! The ABI 1.51 checks both probes run, area by area, and the worlds the graph probes in
//! `graph_categories.rs` are held to the same answers in.

#![allow(dead_code)]

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// Calls `function` on `type_name` and reads its properties `names` back.
fn run(
    host: &mut ScriptHost,
    world: &mut World,
    entity: Entity,
    type_name: &str,
    function: &str,
    names: &[&str],
) -> Vec<(String, PropertyValue)> {
    host.call_function(world, entity, type_name, function, &[])
        .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"));
    names
        .iter()
        .map(|name| {
            let value = host
                .get_property(world, entity, type_name, name)
                .unwrap_or_else(|| panic!("{type_name}.{name} missing"));
            ((*name).to_owned(), value)
        })
        .collect()
}

fn assert_answers(
    type_name: &str,
    got: &[(String, PropertyValue)],
    want: &[(&str, PropertyValue)],
) {
    for (name, value) in want {
        let found = got.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        assert_eq!(found, Some(value), "{type_name}: {name}");
    }
}

// ----- 2D extras (Phases 58d and 58c) ---------------------------------------------------------

/// The longer of the two events' names: past the SDKs' first 64-byte buffer.
pub const LONG_EVENT: &str =
    "sounds/footsteps/gravel_heavy_boot_left_foot_variation_three_of_seven.ogg";

/// An entity with a 2D skeleton whose `walk` clip passed a footstep and a sound in its last
/// step (the engine's own `events_between`, as `update_2d` fills `fired`), and a 2D light.
pub fn two_d_extras_world(world: &mut World) -> Entity {
    use ackee_2d::skeleton::{Bone, Clip, ClipEvent, EventKind, Local, Skeleton};
    use ackee_render::two_d::{Light2d, Skeleton2d};
    let event = |time: f32, name: &str, kind: EventKind| ClipEvent {
        time,
        name: name.to_owned(),
        kind,
        bone: None,
        ints: Vec::new(),
        floats: Vec::new(),
        strings: Vec::new(),
    };
    let clip = Clip {
        name: "walk".into(),
        duration: 1.0,
        looping: true,
        tracks: Vec::new(),
        deforms: Vec::new(),
        events: vec![
            event(0.1, "step", EventKind::Event),
            event(0.5, LONG_EVENT, EventKind::Sound),
            event(0.8, "late", EventKind::Event),
        ],
    };
    let fired = clip.events_between(0.0, 0.6).into_iter().cloned().collect();
    let skeleton = Skeleton {
        name: "figure".into(),
        bones: vec![Bone {
            name: "root".into(),
            parent: None,
            setup: Local::default(),
            length: 0.0,
        }],
        slots: Vec::new(),
        clips: vec![clip],
        ik: Vec::new(),
    };
    world.spawn_bundle((
        Transform::default(),
        Skeleton2d {
            skeleton,
            clip: Some("walk".into()),
            seconds: 0.6,
            speed: 1.0,
            slots: Vec::new(),
            scale: 0.01,
            fired,
        },
        Light2d::default(),
    ))
}

/// What `listen` answers: two events (the third is past the step), the second a sound with
/// the long name, the light shaped and a negative softness refused.
pub fn two_d_extras_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I32};
    vec![
        ("has", Bool(true)),
        ("count", I32(2)),
        ("first_step", Bool(true)),
        ("second_length", I32(LONG_EVENT.len() as i32)),
        ("second_sound", Bool(true)),
        ("shaped", Bool(true)),
        ("refused", Bool(true)),
    ]
}

/// The light as `listen` leaves it.
pub fn check_two_d_extras_world(world: &World, entity: Entity) {
    let light = world.get::<ackee_render::two_d::Light2d>(entity).unwrap();
    assert_eq!(
        (light.height, light.softness, light.penetration),
        (2.5, 0.75, 0.125),
        "shaped, and the refused shape changed nothing"
    );
}

/// `type_name`'s `listen` makes every ABI 1.51 2D call; both probes must report the same.
pub fn check_two_d_extras(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = two_d_extras_world(world);
    host.add_script(world, entity, type_name).unwrap();
    let names: Vec<&str> = two_d_extras_answers().iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "listen", &names);
    assert_answers(type_name, &got, &two_d_extras_answers());
    check_two_d_extras_world(world, entity);
}

// ----- Weather surfaces and the weather an entity feels (Phases 53f and 54a) ------------------

/// Where `Wader` and the graph probe ask: a path ploughed through deep snow, the drift beside
/// it, and a rut in the mud.
pub const PATH: [f32; 3] = [5.0, 0.0, 0.0];
pub const DRIFT: [f32; 3] = [5.0, 0.0, 3.0];
pub const RUT: [f32; 3] = [4.0, 0.0, -10.0];

/// A world with the engine's weather and surface simulation: ground soaked and rutted along
/// z = -10, then half a metre of snow with a path ploughed along z = 0; weather at 10 C with a
/// volume of -20 C that only the undead feel. The probe's entity is undead and stands in it;
/// `Bare` has no place. The engine's bridges are installed on `host`. Returns the entity.
pub fn weather_surfaces_world(host: &mut ScriptHost, world: &mut World) -> Entity {
    use ackee_core::math::Vec3;
    use ackee_engine::scene::weather_map::{
        DeepSnowDesc, SurfaceFeaturesDesc, WeatherOverrideDesc, WeatherVolumeDesc,
        WeatherVolumeShapeDesc,
    };
    use ackee_engine::surface::{Ground, Precipitation, SurfaceGrid, SurfaceSettings};
    use ackee_engine::weather_map::{PlacedVolume, WeatherMap};
    let step = 1.0 / 60.0;
    let open = |_x: f32, _z: f32| Ground {
        height: Some(0.0),
        ..Default::default()
    };
    let nothing = |_x: f32, _z: f32, _from: f32| Some(0.0);
    let mut grid = SurfaceGrid::new(&Precipitation::default(), SurfaceSettings::default());
    grid.set_features(Some(SurfaceFeaturesDesc {
        deep_snow: Some(DeepSnowDesc::default()),
        mud: true,
        mud_smoothing_seconds: 60.0,
        ..Default::default()
    }));
    let run = |grid: &mut SurfaceGrid, weather: &Precipitation, seconds: f32| {
        for _ in 0..(seconds / step).round() as u32 {
            grid.advance(weather, step, Vec3::ZERO, &open);
            grid.advance_details(weather, step, Vec3::ZERO, &nothing);
        }
    };
    let rain = Precipitation {
        rain: 1.0,
        temperature: 12.0,
        wind: 2.0,
        wind_direction: [1.0, 0.0],
        ..Default::default()
    };
    run(&mut grid, &rain, 20.0);
    for x in 0..10 {
        grid.stamp_track(Vec3::new(x as f32, 0.0, -10.0), 0.3, 0.6);
    }
    let snow = Precipitation {
        snow: 1.0,
        temperature: -6.0,
        wind_direction: [1.0, 0.0],
        ..Default::default()
    };
    run(&mut grid, &snow, 50.0);
    for i in 0..20 {
        let from = Vec3::new(i as f32 * 0.5, 0.0, 0.0);
        grid.plough(from, from + Vec3::new(0.5, 0.0, 0.0), 0.35);
    }
    world.insert_resource(grid);

    let desc = ackee_scene::format::WeatherDesc {
        temperature: 10.0,
        ..Default::default()
    };
    ackee_engine::weather::insert_weather(world, &desc, 7, &super::workspace_root());
    let mut map = WeatherMap::new(None);
    map.volumes.push(PlacedVolume {
        desc: WeatherVolumeDesc {
            shape: WeatherVolumeShapeDesc::Sphere { radius: 100.0 },
            falloff: 0.0,
            weather: WeatherOverrideDesc {
                temperature: Some(-20.0),
                ..Default::default()
            },
            affects: ackee_gameplay::tags::TagQuery::parse("Faction.Undead"),
            ..Default::default()
        },
        center: Vec3::ZERO,
        rotation: Default::default(),
        order: 0,
    });
    world.insert_resource(map);
    world.spawn_bundle((ackee_scene::Name("Bare".into()),));
    ackee_engine::character_api::install(host);
    world.spawn_bundle((
        Transform::from_xyz(10.0, 0.0, 0.0),
        ackee_scene::gameplay::GameplayTags(ackee_gameplay::tags::TagSet::of(["Faction.Undead"])),
    ))
}

/// What `wade` answers, read from the engine's own grid and weather.
pub fn weather_surfaces_answers(world: &World) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32};
    let grid = world
        .resource::<ackee_engine::surface::SurfaceGrid>()
        .unwrap();
    let path = grid.deep_snow_resistance_at(PATH[0], PATH[2]);
    let drift = grid.deep_snow_resistance_at(DRIFT[0], DRIFT[2]);
    let depth = grid.deep_snow_at(PATH[0], PATH[2]);
    let mud = grid.mud_at(RUT[0], RUT[2]);
    assert!(
        path < drift,
        "the path wades easier: {path} against {drift}"
    );
    assert!(
        depth > 0.0 && mud > 0.0,
        "snow on the path {depth}, a rut {mud}"
    );
    vec![
        ("has", Bool(true)),
        ("resistance_path", F32(path)),
        ("resistance_drift", F32(drift)),
        ("depth_path", F32(depth)),
        ("mud", F32(mud)),
        ("felt", Bool(true)),
        ("felt_temperature", F32(-20.0)),
        ("bare_feels", Bool(false)),
    ]
}

/// `type_name`'s `wade` makes every ABI 1.51 surface call and `weather_for`; both probes must
/// report what the engine's grid and weather say.
pub fn check_weather_surfaces(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = weather_surfaces_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = weather_surfaces_answers(world);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "wade", &names);
    assert_answers(type_name, &got, &want);
}
