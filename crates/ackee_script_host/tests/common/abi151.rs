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

// ----- The far field (Phase 77) ------------------------------------------------------------------

/// A world with two data layers (`night` off, `day` on) and a streaming grid of 256 m cells
/// in memory: cell (0, 0) in the world, (1, 0) loading, (0, 1) not asked for, and the clock
/// held. The origin has moved 256 m along x, so the probes' points (relative to it) are 256 m
/// short of the grid's absolute ones. The engine's bridges are installed on `host`.
pub fn far_field_world(host: &mut ScriptHost, world: &mut World) -> Entity {
    use ackee_engine::scene::far_field::{CellCoord, CellKey, DataLayerDesc, WorldPartitionDesc};
    use ackee_engine::world_grid::{CellState, GridSource, WorldGrid};
    let settings = WorldPartitionDesc {
        data_layers: vec![
            DataLayerDesc {
                name: "night".into(),
                active: false,
            },
            DataLayerDesc {
                name: "day".into(),
                active: true,
            },
        ],
        ..Default::default()
    };
    ackee_engine::data_layers::install(world, Some(&settings));
    let key = |x: i32, z: i32| CellKey {
        layer: "main".into(),
        cell: CellCoord { x, z },
    };
    let cells = [key(0, 0), key(1, 0), key(0, 1)]
        .into_iter()
        .map(|k| (k, ackee_engine::scene::format::SceneFile::default()))
        .collect();
    let mut grid = WorldGrid::new(settings, "level.cells".into(), GridSource::Memory(cells));
    grid.cells.insert(
        key(0, 0),
        CellState::Added {
            handle: 1,
            namespace: 9,
        },
    );
    grid.cells.insert(key(1, 0), CellState::Loading);
    grid.stats.held = true;
    world.insert_resource(grid);
    world.insert_resource(ackee_scene::world_origin::WorldOrigin {
        offset: [256.0, 0.0, 0.0],
        epoch: 1,
        settings: None,
    });
    ackee_engine::character_api::install(host);
    world.spawn_bundle((Transform::default(),))
}

/// What `survey` answers.
pub fn far_field_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I32};
    vec![
        ("has", Bool(true)),
        ("night_before", I32(0)),
        ("switched", Bool(true)),
        ("night_after", I32(1)),
        ("day", I32(1)),
        ("nowhere_switched", Bool(false)),
        ("nowhere", I32(-1)),
        ("in_world", I32(3)),
        ("loading", I32(1)),
        ("idle", I32(0)),
        ("no_cell", I32(-1)),
        ("no_layer", I32(-1)),
        ("ready", Bool(true)),
        ("not_ready", Bool(false)),
        ("held", Bool(true)),
    ]
}

/// The night layer is on once the frame's switches are made.
pub fn check_far_field_world(world: &mut World) {
    use ackee_engine::data_layers::{DataLayerSwitches, apply_switches, is_active};
    assert_eq!(
        is_active(world, "night"),
        Some(false),
        "switched at the frame's end"
    );
    assert_eq!(
        world.resource::<DataLayerSwitches>().map(|s| s.0.clone()),
        Some(vec![("night".to_owned(), true)])
    );
    apply_switches(world);
    assert_eq!(is_active(world, "night"), Some(true));
    assert!(world.resource::<DataLayerSwitches>().is_none());
}

/// `type_name`'s `survey` makes every ABI 1.51 far field call; both probes must report the same.
pub fn check_far_field(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = far_field_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = far_field_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "survey", &names);
    assert_answers(type_name, &got, &want);
    check_far_field_world(world);
}

// ----- Materials on one entity (Phase 74c) ---------------------------------------------------

/// A headless world (no renderer, so no graph answers a parameter the entity has not set) with
/// the engine's bridges installed on `host`. Returns the probe's entity.
pub fn entity_materials_world(host: &mut ScriptHost, world: &mut World) -> Entity {
    ackee_engine::character_api::install(host);
    world.spawn_bundle((Transform::default(),))
}

/// What `paint` answers.
pub fn entity_materials_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32};
    vec![
        ("has", Bool(true)),
        ("set", Bool(true)),
        ("read_y", F32(0.5)),
        ("missing", Bool(true)),
        ("refused_nan", Bool(true)),
        ("refused_empty", Bool(true)),
    ]
}

/// The entity's component after `paint`: the one value, the refused ones not kept.
pub fn check_entity_materials_painted(world: &World, entity: Entity) {
    let parameters = world
        .get::<ackee_engine::materials::EntityParameters>(entity)
        .expect("an engine component");
    assert_eq!(
        parameters.values,
        std::collections::BTreeMap::from([("glow".to_owned(), [1.0, 0.5, 0.25, 1.0])])
    );
}

/// After `wipe`: the component is there, empty, so a client hears of the clear.
pub fn check_entity_materials_wiped(world: &World, entity: Entity) {
    let parameters = world
        .get::<ackee_engine::materials::EntityParameters>(entity)
        .expect("kept, empty");
    assert!(parameters.values.is_empty());
}

/// `type_name`'s `paint` and `wipe` make every ABI 1.51 per-entity material call; both probes
/// must report the same and leave the same component behind.
pub fn check_entity_materials(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = entity_materials_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = entity_materials_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "paint", &names);
    assert_answers(type_name, &got, &want);
    check_entity_materials_painted(world, entity);
    let got = run(host, world, entity, type_name, "wipe", &["cleared", "gone"]);
    assert_answers(
        type_name,
        &got,
        &[
            ("cleared", PropertyValue::Bool(true)),
            ("gone", PropertyValue::Bool(true)),
        ],
    );
    check_entity_materials_wiped(world, entity);
}

// ----- Effects' data channels (Phases 76d and 76f) ---------------------------------------------

/// A world with one data channel, `impacts` (four particles an event, 200 events a second, 400
/// particles, culled past 40 m from the camera, which is at the origin without one), pooled by
/// its own emitter, and the engine's bridges on `host`. Returns the probe's entity and the pool.
pub fn fx_channels_world(host: &mut ScriptHost, world: &mut World) -> (Entity, Entity) {
    use ackee_engine::effects::DataChannelPools;
    use ackee_engine::fx::channels::{ChannelDesc, DataChannel};
    let emitter = ackee_render::ParticleEmitter::new(
        ackee_scene::format::ParticlesDesc {
            rate: 0.0,
            max_particles: 4096,
            lifetime: [0.5, 0.9],
            ..Default::default()
        },
        None,
        7,
    );
    let pool = world.spawn_bundle((Transform::default(), emitter));
    let desc = ChannelDesc {
        name: "impacts".into(),
        particles_per_event: 4,
        events_per_second: 200.0,
        max_particles: 400,
        cull_distance: 40.0,
    };
    world.insert_resource(DataChannelPools {
        channels: vec![(pool, DataChannel::new(desc))],
    });
    ackee_engine::character_api::install(host);
    (world.spawn_bundle((Transform::default(),)), pool)
}

/// What `spark` answers: two written, nothing drained yet.
pub fn fx_channels_written() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I64};
    vec![
        ("has", Bool(true)),
        ("written", Bool(true)),
        ("nowhere", Bool(false)),
        ("refused", Bool(true)),
        ("count_written", I64(2)),
        ("count_taken", I64(0)),
        ("count_culled", I64(0)),
        ("count_over_budget", I64(0)),
        ("count_particles", I64(0)),
        ("no_stats", Bool(true)),
    ]
}

/// What `read` answers once the frame has drained the channel: the near impact burst its four
/// particles, the far one was culled.
pub fn fx_channels_drained() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::I64;
    vec![
        ("count_written", I64(2)),
        ("count_taken", I64(1)),
        ("count_culled", I64(1)),
        ("count_over_budget", I64(0)),
        ("count_particles", I64(4)),
    ]
}

/// Drains the channel as the engine does at the end of a frame, and checks the pool burst.
pub fn drain_fx_channels(world: &mut World, pool: Entity) {
    ackee_engine::effects::drain_channels(world, 1.0 / 60.0);
    let emitter = world.get::<ackee_render::ParticleEmitter>(pool).unwrap();
    assert_eq!(emitter.particles.len(), 4, "one burst of four");
}

/// `type_name`'s `spark` and `read` make every ABI 1.51 data channel call; both probes must
/// report the same and burst the same particles.
pub fn check_fx_channels(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let (entity, pool) = fx_channels_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = fx_channels_written();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "spark", &names);
    assert_answers(type_name, &got, &want);
    drain_fx_channels(world, pool);
    let want = fx_channels_drained();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "read", &names);
    assert_answers(type_name, &got, &want);
}

// ----- Text (Phases 70c, 70d and 70f) ----------------------------------------------------------

/// The IME's composition the probes read: three kana, the caret after the second (winit's
/// cursor range ends at byte 6).
pub const COMPOSING: &str = "\u{306B}\u{307B}\u{3093}";
/// What the probes copy.
pub const COPIED: &str = "\u{30B3}\u{30D4}\u{30FC} copied";

/// A frame's input with Home, End and Delete pressed, Ctrl held and V pressed, and the IME
/// composing [`COMPOSING`]; the strings in English with a German table; the engine's bridges on
/// `host`. Returns the probe's entity.
pub fn text_extras_world(host: &mut ScriptHost, world: &mut World) -> Entity {
    use ackee_platform::{Composition, Input, KeyCode};
    use ackee_scene::strings::{StringTable, Strings};
    let mut input = Input::default();
    for key in [
        KeyCode::Home,
        KeyCode::End,
        KeyCode::Delete,
        KeyCode::ControlLeft,
        KeyCode::KeyV,
    ] {
        input.set_key(key, true);
    }
    input.set_composition(Some(Composition {
        text: COMPOSING.into(),
        cursor: Some((3, 6)),
    }));
    world.insert_resource(input);
    let table = |go: &str| StringTable::parse(&format!("{{ \"go\": \"{go}\" }}")).unwrap();
    world.insert_resource(Strings {
        tables: [
            ("en".to_owned(), table("Go")),
            ("de".to_owned(), table("Los")),
        ]
        .into(),
        locale: "en".into(),
        default_locale: "en".into(),
        missing: Default::default(),
    });
    ackee_engine::character_api::install(host);
    world.spawn_bundle((Transform::default(),))
}

/// What `write` answers.
pub fn text_extras_written() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I64, String};
    vec![
        ("has", Bool(true)),
        ("composing", String(COMPOSING.into())),
        ("composing_caret", I64(6)),
        ("pressed_home", Bool(true)),
        ("pressed_end", Bool(true)),
        ("pressed_delete", Bool(true)),
        ("pasted", String(COPIED.into())),
        ("switched", Bool(true)),
        ("refused", Bool(true)),
        ("locale", String("de".into())),
    ]
}

/// What `write` left in the world: the candidate window's place, the clipboard, the styled
/// text drawn and the language.
pub fn check_text_extras_world(world: &World) {
    use ackee_scene::ui::{TextAlign, TextStyle, UiCanvas, UiCommand};
    let capture = world.resource::<ackee_platform::TextCapture>().unwrap();
    assert_eq!(capture.area, Some([10.0, 20.0, 2.0, 17.0]));
    let clipboard = world.resource::<ackee_platform::Clipboard>().unwrap();
    assert_eq!(clipboard.text(), COPIED);
    let canvas = world.resource::<UiCanvas>().unwrap();
    let styled: Vec<&UiCommand> = canvas
        .commands
        .iter()
        .filter(|c| matches!(c, UiCommand::StyledText { .. }))
        .collect();
    assert_eq!(
        styled,
        [&UiCommand::StyledText {
            position: [40.0, 60.0],
            size: 24.0,
            color: [1.0, 0.5, 0.25, 1.0],
            align: TextAlign::Center,
            font: 0,
            max_width: 300.0,
            text: "Styled \u{65E5}\u{672C}".into(),
            style: TextStyle {
                distance_field: true,
                letter_spacing: 1.5,
                line_height: 1.25,
                justify: false,
                max_lines: 2,
                ellipsis: true,
                outline_width: 2.0,
                outline_color: [0.0, 0.0, 0.0, 1.0],
                shadow_offset: [2.0, 3.0],
                shadow_softness: 1.5,
                shadow_color: [0.0, 0.0, 0.0, 0.5],
            },
        }]
    );
    let strings = world.resource::<ackee_scene::strings::Strings>().unwrap();
    assert_eq!(strings.locale, "de");
}

/// Where the widget kit's field puts the IME's window over [`text_extras_world`]'s input, in
/// hundredths of a UI unit: after the composition's first two kana, at the field's text start.
pub fn text_extras_ime_x() -> i64 {
    let fonts = ackee_render::text::UiFonts::default();
    let kana = ackee_render::text::measure(&fonts, 0, 17.0, &COMPOSING[..6], 0.0)[0];
    ((248.0 + kana) * 100.0).round() as i64
}

/// What three frames of the kit's text field over [`text_extras_world`]'s input answer: the
/// clipboard pasted after "xyz", Home, and the composition drawn at the caret.
pub fn text_extras_edited() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I64, String};
    vec![
        ("field", String(format!("xyz{COPIED}"))),
        ("field_caret", I64(0)),
        ("field_ime", I64(text_extras_ime_x())),
        ("field_copied", Bool(false)),
    ]
}

/// Ctrl+A and Ctrl+C, nothing composed: the next frame's input.
pub fn select_all_and_copy(world: &mut World) {
    use ackee_platform::{Input, KeyCode};
    let mut input = Input::default();
    for key in [KeyCode::ControlLeft, KeyCode::KeyA, KeyCode::KeyC] {
        input.set_key(key, true);
    }
    world.insert_resource(input);
}

/// `type_name`'s `write`, `edit` and `copy` make every ABI 1.51 text call and run the widget
/// kit over the engine's input; both probes must answer and leave the same.
pub fn check_text_extras(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = text_extras_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = text_extras_written();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "write", &names);
    assert_answers(type_name, &got, &want);
    check_text_extras_world(world);
    let want = text_extras_edited();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "edit", &names);
    assert_answers(type_name, &got, &want);
    let capture = world.resource::<ackee_platform::TextCapture>().unwrap();
    assert!(capture.wanted, "the IME is on for the focused field");
    assert_eq!(
        capture.area.map(|a| (a[0] * 100.0).round() as i64),
        Some(text_extras_ime_x()),
        "the candidate window beside the composition's caret"
    );
    select_all_and_copy(world);
    let want = [
        ("field_copied", PropertyValue::Bool(true)),
        ("field_caret", PropertyValue::I64(19)),
    ];
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "copy", &names);
    assert_answers(type_name, &got, &want);
    let clipboard = world.resource::<ackee_platform::Clipboard>().unwrap();
    assert_eq!(
        clipboard.text(),
        format!("xyz{COPIED}"),
        "the copy reached the clipboard"
    );
}

// ----- Online (Phases 69b and 69c) -------------------------------------------------------------

/// A player on the probes' board whose name is longer than the SDKs' first 64-byte buffer.
pub const LONG_PLAYER: &str =
    "a_player_whose_name_is_longer_than_the_sixty_four_bytes_a_first_buffer_holds";

/// Why the probes' server refused them.
pub const REFUSED: &str = "the server is full (4 clients)";

/// A recording store with a board of four (carol 90, player 70, bob 50, [`LONG_PLAYER`] 30),
/// carol the player's friend, and five lobbies (two of them coop at level 5 or more with
/// places free); the engine's bridges on `host` and a refusal from a full server. Returns the
/// probe's entity.
pub fn online_world(host: &mut ScriptHost, world: &mut World) -> Entity {
    use ackee_platform_services::{Lobby, RecordingServices, Services};
    let mut store = RecordingServices::new(&[]);
    store.boards.insert(
        "arena".into(),
        [
            ("player", 70),
            ("carol", 90),
            ("bob", 50),
            (LONG_PLAYER, 30),
        ]
        .into_iter()
        .map(|(name, score)| (name.to_owned(), score))
        .collect(),
    );
    store.friends.insert("carol".into());
    let lobby = |id: u64, mode: &str, level: &str, name: &str, members: usize, max: u32| Lobby {
        id,
        owner: "a".into(),
        members: (0..members).map(|i| format!("m{i}")).collect(),
        max_members: max,
        data: [("mode", mode), ("level", level), ("name", name)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    };
    for lobby in [
        lobby(1, "coop", "7", "Alpha", 1, 4),
        lobby(2, "coop", "3", "Beta", 2, 4),
        lobby(3, "versus", "9", "Gamma", 1, 2),
        lobby(4, "coop", "12", "Delta", 4, 4),
        lobby(5, "coop", "8", "Epsilon", 3, 8),
    ] {
        store.lobbies.insert(lobby.id, lobby);
    }
    world.insert_resource(Services::new(Box::new(store)));
    world.insert_resource(ackee_engine::netplay::NetRefusal(REFUSED.into()));
    ackee_engine::character_api::install(host);
    world.spawn_bundle((Transform::default(),))
}

/// What `rank` answers.
pub fn online_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I64, String};
    vec![
        ("has", Bool(true)),
        ("none_before", Bool(true)),
        ("requested", Bool(true)),
        (
            "top",
            String(format!("2:player:70;3:bob:50;4:{LONG_PLAYER}:30;")),
        ),
        ("refused", Bool(true)),
        ("friends", String("1:carol:90;2:player:70;".into())),
        ("found", I64(2)),
        ("lobbies", String("1:1/4:Alpha:1;5:3/8:Epsilon:1;".into())),
        ("too_many", Bool(true)),
        ("refusal", String(REFUSED.into())),
    ]
}

/// What the store was asked: the top range and the friends', never the empty range, and one
/// search with both filters.
pub fn check_online_store(world: &World) {
    let services = world
        .resource::<ackee_platform_services::Services>()
        .unwrap();
    let calls = format!("{:?}", services.backend);
    for call in [
        "scores arena Top { first: 2, last: 4 }",
        "scores arena Friends",
        "lobby search LobbyQuery",
        "comparison: GreaterOrEqual, value: Number(5)",
        "open_slots: Some(1)",
        "distance: Some(Worldwide)",
        "max_results: Some(10)",
    ] {
        assert!(calls.contains(call), "no `{call}` in {calls}");
    }
    assert!(
        !calls.contains("first: 3, last: 1"),
        "an empty range never reaches the store"
    );
    assert_eq!(
        calls.matches("lobby search").count(),
        1,
        "a query with too many filters never reaches the store"
    );
}

/// `type_name`'s `rank` makes every ABI 1.51 online call against the recording store; both
/// probes must answer the same and ask the store the same.
pub fn check_online(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = online_world(host, world);
    host.add_script(world, entity, type_name).unwrap();
    let want = online_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "rank", &names);
    assert_answers(type_name, &got, &want);
    check_online_store(world);
}

// ----- Instruments (Phases 85b and 85c) -------------------------------------------------------

/// The arguments of the second line typed for `probe.give`: past the SDKs' first 64-byte buffer.
pub const LONG_ARGS: &str =
    "a_very_long_item_name_that_does_not_fit_the_first_buffer_of_sixty_four_bytes x2";

/// The probes' console variables, in the process's one registry.
pub const PROBE_CVARS: [&str; 5] = [
    "probe.gravity",
    "probe.god",
    "probe.mode",
    "probe.lives",
    "probe.bad",
];

/// Holds the checks that use the probes' console variables one at a time (the registry is the
/// process's) and forgets the values an earlier check gave them.
pub fn instruments_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for name in PROBE_CVARS {
        let _ = ackee_core::cvar::reset(name, ackee_core::cvar::Source::Console);
    }
    guard
}

/// A world with the engine's console (as a development build's window has) and an entity for
/// the probe.
pub fn instruments_world(world: &mut World) -> Entity {
    world.insert_resource(ackee_engine::dev_console::DevConsole::new(None));
    world.spawn_bundle((Transform::default(),))
}

/// What `configure` answers.
pub fn configure_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F64, I32, String};
    vec![
        ("has", Bool(true)),
        ("registered", I32(4)),
        ("bad_default", Bool(true)),
        ("same_again", Bool(true)),
        ("other_def", Bool(true)),
        ("gravity", F64(9.5)),
        ("god", Bool(false)),
        ("mode", String("normal".into())),
        ("lives_text", String("3".into())),
        ("unknown", Bool(true)),
        ("set_ok", Bool(true)),
        ("set_refused", Bool(true)),
        ("lives_after", F64(5.0)),
        ("generation_moved", Bool(true)),
        ("command_ok", Bool(true)),
        ("built_in_refused", Bool(true)),
        ("variable_refused", Bool(true)),
        ("none_waiting", Bool(true)),
    ]
}

/// Types the lines the player would between `configure` and `listen`: the module's cheat
/// command twice (alone, cheats run), a choice and the cheat flag set from the console.
pub fn type_console_lines(world: &mut World) {
    use ackee_engine::dev_console::run_line;
    let help = run_line(world, "help probe.give").unwrap();
    assert_eq!(
        help,
        ["probe.give <item> [count] - gives the player something"]
    );
    assert_eq!(
        run_line(world, "probe.give sword  3").unwrap(),
        Vec::<std::string::String>::new()
    );
    assert!(
        run_line(world, &format!("probe.give {LONG_ARGS}"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        run_line(world, "probe.mode hard").unwrap(),
        ["probe.mode = hard (console)"]
    );
    assert_eq!(
        run_line(world, "probe.god true").unwrap(),
        ["probe.god = true (console)"]
    );
}

/// What `listen` answers.
pub fn listen_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I32, String};
    vec![
        ("first", String("sword 3".into())),
        ("second_length", I32(LONG_ARGS.len() as i32)),
        ("third_none", Bool(true)),
        ("mode_now", String("hard".into())),
        ("god_now", Bool(true)),
    ]
}

/// What the console shows once the frame's printed lines are in: the probe's two lines.
pub fn check_console_printed(world: &mut World) {
    ackee_engine::dev_console::run_line(world, "echo done").unwrap();
    let console = world
        .resource::<ackee_engine::dev_console::DevConsole>()
        .unwrap();
    let transcript = console.console.transcript();
    for line in ["probe ready", "gave sword 3"] {
        assert!(
            transcript.iter().any(|shown| shown == line),
            "no `{line}` in {transcript:?}"
        );
    }
}

/// `type_name`'s `configure` registers its variables and command, the console runs lines for
/// them, and `listen` takes the lines and reads the values; both probes must answer the same.
pub fn check_instruments(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let _lock = instruments_lock();
    let entity = instruments_world(world);
    host.add_script(world, entity, type_name).unwrap();
    let want = configure_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "configure", &names);
    assert_answers(type_name, &got, &want);
    type_console_lines(world);
    let want = listen_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "listen", &names);
    assert_answers(type_name, &got, &want);
    check_console_printed(world);
}

// ----- Servers (Phases 88c, 88d and 88e) -----------------------------------------------------

/// The violation the replay world's anti-cheat service reports.
pub const VIOLATION: &str = "the client's memory was modified";

/// Which component type and function make each step of the servers check: the SDKs' probes
/// keep the six functions on one type, the graph probe has a type each (`probe`).
#[derive(Debug, Clone, Copy)]
pub struct ServersProbe<'a> {
    pub serve: (&'a str, &'a str),
    pub save: (&'a str, &'a str),
    pub watch: (&'a str, &'a str),
    pub scrub: (&'a str, &'a str),
    pub finish: (&'a str, &'a str),
    pub after: (&'a str, &'a str),
}

impl ServersProbe<'_> {
    /// One type with the six functions.
    pub fn one(type_name: &str) -> ServersProbe<'_> {
        ServersProbe {
            serve: (type_name, "serve"),
            save: (type_name, "save"),
            watch: (type_name, "watch"),
            scrub: (type_name, "scrub"),
            finish: (type_name, "finish"),
            after: (type_name, "after"),
        }
    }
}

/// A floor and a replicated crate.
const SERVERS_LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false))),
])"#;

/// A game on the servers check's level, saving into `dir`'s `saves` (the server and the replay
/// share it), with the modules `load` loads.
fn servers_game(
    dir: &std::path::Path,
    load: &dyn Fn(&mut ackee_engine::App),
) -> ackee_engine::Simulation {
    use ackee_engine::game::{GameAssets, GamePlugin};
    let net = ackee_engine::net::NetConfig {
        snapshot_rate: 60,
        ..Default::default()
    };
    let mut app = ackee_engine::App::new();
    app.set_fixed_delta(Some(net.tick_step()))
        .add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.to_owned(),
                scene: dir.join("level.ron"),
                save_dir: dir.join("saves"),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: Default::default(),
            net,
        });
    load(&mut app);
    app.into_simulation().unwrap()
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

/// Adds `type_name` to `entity` in the game's world.
fn add(game: &mut ackee_engine::Simulation, entity: Entity, type_name: &str) {
    game.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| host.add_script(world, entity, type_name))
        .unwrap_or_else(|e| panic!("{type_name}: {e}"));
}

/// Calls `function` on `type_name` in the game's world and reads `names` back.
fn call(
    game: &mut ackee_engine::Simulation,
    entity: Entity,
    (type_name, function): (&str, &str),
    names: &[&str],
) -> Vec<(String, PropertyValue)> {
    game.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            run(host, world, entity, type_name, function, names)
        })
}

fn property(
    game: &ackee_engine::Simulation,
    entity: Entity,
    type_name: &str,
    name: &str,
) -> PropertyValue {
    let world = game.world();
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, type_name, name)
        .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
}

/// What `serve` answers.
pub fn serve_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, String, U64};
    vec![
        ("grouped", Bool(true)),
        ("groups", U64(0b101)),
        ("client_grouped", Bool(true)),
        ("stranger", Bool(false)),
        ("slept", Bool(true)),
        ("flushed", Bool(true)),
        ("woke", Bool(true)),
        ("flush_awake", Bool(false)),
        ("spectating", Bool(true)),
        ("recording", Bool(true)),
        ("record_again", Bool(false)),
        ("server_violation", String(std::string::String::new())),
    ]
}

/// What `save` answers.
pub fn save_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::Bool;
    vec![
        ("save_escape", Bool(false)),
        ("saved", Bool(true)),
        ("save_again", Bool(false)),
    ]
}

/// What `after` answers.
pub fn finish_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::Bool;
    vec![("playing_after", Bool(false)), ("seek_after", Bool(false))]
}

/// The tick `watch` seeks to: inside the recording the check makes.
pub const SEEK_TICK: u64 = 100;

/// The server check: a dedicated server and a client over the loopback, each with the probe on
/// its crate. The server's probe groups the crate and the client, sleeps, flushes and wakes it,
/// makes the client a spectator and records; its replicated fields reach the client as their
/// flags say (an owner-only field never, an initial-only field not again); the probe saves the
/// recording; a third world plays it, seeks and pauses it, reads the anti-cheat's word and stops.
/// `load` loads the probe's modules into each game; `fields` names the serving type, whose
/// replicated fields are `secret` (owner only), `score` (skip owner) and `motd` (initial only).
pub fn check_servers(test: &str, load: &dyn Fn(&mut ackee_engine::App), probe: ServersProbe<'_>) {
    use PropertyValue::{Bool, I32, String};
    use ackee_engine::net::{Dormant, FieldCondition, LoopbackHub, NetGroups, NetRole, PeerId};
    use ackee_engine::netplay::{self, ServerSession, start_client, start_server};

    let dir = super::workspace_root()
        .join("target")
        .join("ackee-test-servers")
        .join(format!("{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), SERVERS_LEVEL).unwrap();

    let (fields, _) = probe.serve;
    let hub = LoopbackHub::with_seed(88);
    let mut server = servers_game(&dir, load);
    let mut client = servers_game(&dir, load);
    // The flags reached the registry the session replicates with.
    {
        let registry = ackee_engine::replication::build_registry(server.world());
        let component = registry
            .index_of(fields)
            .unwrap_or_else(|| panic!("{fields} is not replicated"));
        let condition = |field: &str| {
            let index = registry
                .component(component)
                .unwrap()
                .field_index(field)
                .unwrap();
            registry.condition(component, index)
        };
        assert_eq!(condition("secret"), FieldCondition::OwnerOnly);
        assert_eq!(condition("score"), FieldCondition::SkipOwner);
        assert_eq!(condition("motd"), FieldCondition::InitialOnly);
    }
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..30 {
        server.step().unwrap();
        client.step().unwrap();
    }
    assert_eq!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .clients(),
        vec![PeerId(1)]
    );
    let server_crate = named(server.world(), "Crate");
    let client_crate = named(client.world(), "Crate");
    add(&mut server, server_crate, probe.serve.0);
    add(&mut client, client_crate, fields);
    if probe.serve.0 != fields {
        add(&mut server, server_crate, fields);
    }

    let want = serve_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = call(&mut server, server_crate, probe.serve, &names);
    assert_answers(probe.serve.0, &got, &want);
    {
        let world = server.world();
        assert_eq!(
            world.get::<NetGroups>(server_crate),
            Some(&NetGroups(0b101))
        );
        assert!(world.get::<Dormant>(server_crate).is_none(), "woken");
        let session = world.resource::<ServerSession>().unwrap();
        assert_eq!(session.client_groups(PeerId(1)), 0b100);
        assert!(netplay::recording(world).is_some());
    }
    for _ in 0..60 {
        server.step().unwrap();
        client.step().unwrap();
    }
    // The client is not the crate's owner: the owner-only field never came, the others did.
    let seen = |client: &ackee_engine::Simulation, name: &str| {
        property(client, client_crate, fields, name)
    };
    assert_eq!(seen(&client, "secret"), I32(0));
    assert_eq!(seen(&client, "score"), I32(11));
    let motd = seen(&client, "motd");
    let set = |game: &mut ackee_engine::Simulation, name: &str, value: i32| {
        game.world_mut()
            .resource_scope::<ScriptHost, _>(|world, host| {
                host.set_property(world, server_crate, fields, name, I32(value))
            })
            .unwrap();
    };
    set(&mut server, "secret", 8);
    set(&mut server, "score", 12);
    set(&mut server, "motd", 4);
    for _ in 0..30 {
        server.step().unwrap();
        client.step().unwrap();
    }
    assert_eq!(seen(&client, "secret"), I32(0), "owner only");
    assert_eq!(seen(&client, "score"), I32(12), "skip owner: everyone else");
    assert_eq!(seen(&client, "motd"), motd, "initial only: not again");

    let want = save_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    if probe.save.0 != probe.serve.0 {
        add(&mut server, server_crate, probe.save.0);
    }
    let got = call(&mut server, server_crate, probe.save, &names);
    assert_answers(probe.save.0, &got, &want);
    let file = dir.join("saves").join("replays").join("probe.acknrep");
    let recording =
        ackee_engine::net::replay::NetRecording::decode(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!dir.join("escape.acknrep").exists());
    assert!(
        netplay::recording(server.world()).is_none(),
        "recording stopped"
    );
    let (first, last) = (
        recording.first_tick().unwrap(),
        recording.last_tick().unwrap(),
    );
    let keyframes = recording.keyframe_ticks().len() as u32;
    assert!(
        keyframes >= 2 && first < SEEK_TICK && SEEK_TICK < last,
        "{keyframes} keyframes, {first}..{last}"
    );

    // A third world, on the same level and saves, plays it back.
    let mut replay = servers_game(&dir, load);
    replay.step().unwrap();
    // The replayed crate takes the replicated fields as the live client's did.
    let replay_crate = named(replay.world(), "Crate");
    add(&mut replay, replay_crate, fields);
    let viewer = replay
        .world_mut()
        .spawn_bundle((ackee_scene::Transform::default(),));
    for (type_name, _) in [probe.watch, probe.scrub, probe.finish, probe.after] {
        let added = replay
            .world()
            .resource::<ScriptHost>()
            .is_some_and(|host| host.has_script(replay.world(), viewer, type_name));
        if !added {
            add(&mut replay, viewer, type_name);
        }
    }
    {
        let world = replay.world_mut();
        world.insert_resource(netplay::NetAntiCheat::default());
        world
            .resource_mut::<netplay::NetAntiCheat>()
            .unwrap()
            .violations
            .extend(["an older warning".to_owned(), VIOLATION.to_owned()]);
    }
    // Asked for in a call, the replay starts at the end of the frame.
    let watched = [
        ("play_missing", Bool(false)),
        ("playing", Bool(true)),
        ("play_twice", Bool(false)),
        ("playing_at_once", Bool(false)),
    ];
    let names: Vec<&str> = watched.iter().map(|(n, _)| *n).collect();
    let got = call(&mut replay, viewer, probe.watch, &names);
    assert_answers(probe.watch.0, &got, &watched);
    replay.step().unwrap();
    assert!(replay.world().resource::<netplay::NetReplay>().is_some());
    let scrubbed = [
        ("first", PropertyValue::U64(first)),
        ("last", PropertyValue::U64(last)),
        ("keyframes", PropertyValue::U32(keyframes)),
        // Started at the end of the last frame: nothing shown yet.
        ("start_tick", PropertyValue::U64(0)),
        ("seek_ok", Bool(true)),
        ("seek_tick", PropertyValue::U64(SEEK_TICK)),
        ("violation", String(VIOLATION.into())),
    ];
    let names: Vec<&str> = scrubbed.iter().map(|(n, _)| *n).collect();
    let got = call(&mut replay, viewer, probe.scrub, &names);
    assert_answers(probe.scrub.0, &got, &scrubbed);
    // Paused at the tick sought: the world shows it.
    for _ in 0..3 {
        replay.step().unwrap();
    }
    let state = netplay::replay_state(replay.world()).unwrap();
    assert_eq!(state.tick, SEEK_TICK);
    let session = replay.world().resource::<netplay::ClientSession>().unwrap();
    assert_eq!(session.snapshot_tick(), Some(SEEK_TICK));

    // Stopped in a call, it ends at the end of the frame.
    call(&mut replay, viewer, probe.finish, &[]);
    assert!(replay.world().resource::<netplay::NetReplay>().is_some());
    replay.step().unwrap();
    assert!(
        replay
            .world()
            .resource::<netplay::ClientSession>()
            .is_none()
    );

    let want = finish_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = call(&mut replay, viewer, probe.after, &names);
    assert_answers(probe.after.0, &got, &want);
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- Game rules (Phases 87a-87f) -------------------------------------------------------------

/// The strike: a cooldown, a cue it fires as a task, then a gameplay event and an external
/// task, with cues as it starts and ends.
pub const RULES_STRIKE: &str = "abilities/strike.ability.ron";
/// The dash: activated as a client's prediction; its cue's name takes the cue past the SDKs'
/// first 64-byte buffer.
pub const RULES_DASH: &str = "abilities/dash.ability.ron";
pub const RULES_LONG_CUE: &str = "Cue.Dash.Go.with_a_trail_of_dust_and_a_whoosh_xx";
/// Bo's team: past the SDKs' first 64-byte buffer.
pub const RULES_LONG_TEAM: &str =
    "The Wardens of the Long Northern Road Who Never Once Turned Back, Blue";
/// The tick a client is predicting when the probe activates the dash.
pub const RULES_PREDICTION_TICK: u64 = 40;

/// A text kept across scene changes, past the SDKs' first 64-byte buffer.
pub fn rules_long_text() -> std::string::String {
    format!("a name kept across levels: {}", "n".repeat(60))
}

/// The record's hero: past the SDKs' first 256-byte text buffer.
pub fn rules_hero() -> std::string::String {
    format!("Ada {}", "h".repeat(300))
}

/// The entities a game rules probe works on.
#[derive(Debug, Clone, Copy)]
pub struct RulesWorld {
    /// The probe's entity: abilities, a machine, a pawn, a perceiver.
    pub me: Entity,
    /// An entity with none of them.
    pub stranger: Entity,
    pub camera: Entity,
    pub rig: Entity,
    /// What a teammate touched (`me` hears of it by the team sense), and what touched `me`.
    pub told: Entity,
    pub toucher: Entity,
}

const RULES_MACHINE: &str = r#"(
    version: 1,
    kind: StateMachine,
    machine: Some((
        entry: "Idle",
        states: [(name: "Idle"), (name: "Alert")],
        transitions: [(from: "Idle", to: "Alert", on: "alert")],
    )),
)"#;

const RULES_SCHEMA: &str = r#"(kind: "progress", version: 2, fields: [
    (name: "coins", type: Int), (name: "visited", type: TextList), (name: "speed", type: Float),
    (name: "hard", type: Bool), (name: "hero", type: Text)],
    migrations: [(from: 1, steps: [Rename(from: "gold", to: "coins")])])"#;

/// A world for the game rules probes: their assets under `target/ackee-test-game-rules/<name>`,
/// the libraries and a client's prediction tick, a match of two teams waiting for two players,
/// a camera and a first-person rig (loaded), and perception after a teammate touched `told`
/// and `toucher` touched the probe's entity. The engine's bridges are installed on `host`.
pub fn game_rules_world(host: &mut ScriptHost, world: &mut World, name: &str) -> RulesWorld {
    use ackee_engine::gameplay_cameras::{CameraRig, update_cameras};
    use ackee_engine::perception::{Perceivable, Perceiver, report_touch, update_perception};
    use ackee_engine::scene::ai::{PerceptionDesc, TeamSenseDesc};
    use ackee_engine::scene::gameplay::{
        AbilityLibrary, CameraRigDesc, EffectLibrary, GameplayAttributes, PredictionTick,
    };
    let dir = super::workspace_root()
        .join("target")
        .join("ackee-test-game-rules")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["ai", "abilities", "effects", "saves"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let strike = r#"(tags: ["Ability.Strike"], cooldown: Some("effects/strike_cooldown.effect.ron"),
        tasks: [Cue("Cue.Strike.Swing"), WaitEvent(event: "Hit"), External("Aim")],
        cues: [(cue: "Cue.Strike.Start"), (cue: "Cue.Strike.End", on: End)])"#;
    let dash = format!(r#"(tasks: [Wait(0.25)], cues: [(cue: "{RULES_LONG_CUE}")])"#);
    for (path, text) in [
        ("ai/guard.states.ron", RULES_MACHINE.to_owned()),
        (RULES_STRIKE, strike.to_owned()),
        (RULES_DASH, dash),
        (
            "effects/strike_cooldown.effect.ron",
            r#"(duration: Timed(30.0), tags: ["Cooldown.Strike"])"#.to_owned(),
        ),
        ("progress.schema.ron", RULES_SCHEMA.to_owned()),
    ] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    world.insert_resource(AbilityLibrary::new(&dir));
    world.insert_resource(EffectLibrary::new(&dir));
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(PredictionTick(RULES_PREDICTION_TICK));
    ackee_engine::game_rules::start_rules(
        world,
        ackee_engine::game_rules::RulesDesc {
            min_players: 2,
            warmup: 0.0,
            respawn_delay: 3.0,
            kill_score: 10,
            teams: vec!["Red".into(), RULES_LONG_TEAM.into()],
            ..Default::default()
        },
    );
    let senses = PerceptionDesc {
        sight: None,
        hearing: None,
        damage: false,
        touch: true,
        team_sense: Some(TeamSenseDesc { radius: 10.0 }),
        memory: 5.0,
        ..Default::default()
    };
    let guard = |team: &str| Perceivable {
        team: team.into(),
        height: 1.6,
    };
    let at = |x: f32| Transform::from_xyz(x, 0.0, 0.0);
    let me = world.spawn_bundle((
        at(0.0),
        GameplayAttributes::default(),
        Perceiver::new(senses.clone()),
        guard("guards"),
    ));
    let mate = world.spawn_bundle((at(2.0), Perceiver::new(senses), guard("guards")));
    let told = world.spawn_bundle((at(3.0), guard("player")));
    let toucher = world.spawn_bundle((at(1.0), guard("player")));
    let stranger = world.spawn_bundle((at(50.0),));
    let camera = world.spawn_bundle((at(0.0), ackee_render::Camera::default()));
    let rig_desc =
        ackee_engine::gameplay_cameras::cameras::RigDesc::parse("(mode: FirstPerson(eye: 1.6))")
            .unwrap();
    let rig = world.spawn_bundle((
        at(0.0),
        CameraRig::new(CameraRigDesc {
            rig: Some(rig_desc),
            asset: None,
            target: None,
        }),
    ));
    update_cameras(world);
    report_touch(world, mate, told);
    report_touch(world, me, toucher);
    update_perception(world);
    use ackee_engine::perception::{Sense, perceives_entity};
    assert_eq!(perceives_entity(world, me, toucher), Some(Sense::Touch));
    assert_eq!(perceives_entity(world, me, told), Some(Sense::Team));
    ackee_engine::character_api::install(host);
    RulesWorld {
        me,
        stranger,
        camera,
        rig,
        told,
        toucher,
    }
}

/// Gives the probe on `entities.me` the other entities, as its `stranger`, `camera`, `rig`,
/// `told` and `toucher` properties.
pub fn give_rules_entities(
    host: &ScriptHost,
    world: &mut World,
    entities: &RulesWorld,
    type_name: &str,
) {
    for (name, entity) in [
        ("stranger", entities.stranger),
        ("camera", entities.camera),
        ("rig", entities.rig),
        ("told", entities.told),
        ("toucher", entities.toucher),
    ] {
        host.set_property(
            world,
            entities.me,
            type_name,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap_or_else(|e| panic!("{type_name}.{name}: {e}"));
    }
}

/// What `begin` answers.
pub fn game_rules_begin_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F64, I32, I64, String, U32, U64};
    vec![
        ("has", Bool(true)),
        ("started", Bool(true)),
        ("state_before", String("".into())),
        ("stranger_sent", Bool(false)),
        ("granted", Bool(true)),
        ("granted_again", Bool(false)),
        ("granted_missing", Bool(false)),
        ("granted_dash", Bool(true)),
        ("strike_id", U64(1)),
        ("activate_again", I32(2)),
        ("active_strike", Bool(true)),
        ("early_finish", U32(0)),
        ("evented", Bool(true)),
        ("finished", U32(1)),
        ("active_after", Bool(false)),
        ("cooling", I32(5)),
        ("dash_id", U64(2)),
        ("cancelled_missing", Bool(false)),
        ("revoked", Bool(true)),
        ("revoked_again", Bool(false)),
        ("event_stranger", Bool(false)),
        ("viewed", Bool(true)),
        ("viewed_stranger", Bool(false)),
        ("shaken", Bool(true)),
        ("modifier", U64(1)),
        ("removed", Bool(true)),
        ("removed_missing", Bool(false)),
        ("turned", Bool(true)),
        ("turned_stranger", Bool(false)),
        ("phase_before", U32(1)),
        ("ada", U32(0)),
        ("bo", U32(1)),
        ("bo_name", String("Bo".into())),
        ("bo_team", String(RULES_LONG_TEAM.into())),
        ("scored_waiting", Bool(false)),
        ("possessed", Bool(true)),
        ("pawn_is_me", Bool(true)),
        ("no_pawn", Bool(true)),
        ("killed", Bool(true)),
        ("killed_again", Bool(false)),
        ("bo_deaths", U32(1)),
        ("bo_alive", Bool(false)),
        ("ada_kills", U32(1)),
        ("no_player", Bool(true)),
        ("kept_coins", I64(42)),
        ("kept_hard", Bool(true)),
        ("kept_speed", F64(2.5)),
        ("kept_hero", String(rules_long_text())),
        ("forgot", Bool(true)),
        ("forgot_again", Bool(false)),
        ("coins_gone", Bool(true)),
        ("saved", Bool(true)),
        ("saved_wrong", Bool(false)),
        ("written_at", U32(2)),
        ("record_coins", I64(42)),
        ("record_visited", String("docks|mill".into())),
        ("record_speed", F64(2.25)),
        ("record_hard", Bool(true)),
        ("record_hero", String(rules_hero())),
        ("record_fields", I32(5)),
        ("no_slot", Bool(true)),
        ("sense_team", U32(4)),
        ("sense_touch", U32(5)),
    ]
}

/// What `begin` did to the world, then the frame's systems run: the machine's first step, the
/// abilities' cues played, and the match set playing.
pub fn check_game_rules_begun(world: &mut World, entities: &RulesWorld) {
    use ackee_engine::scene::gameplay::{GameplayAbilities, Possessed};
    let me = entities.me;
    let abilities = &world.get::<GameplayAbilities>(me).expect("granted").0;
    assert_eq!(
        abilities.predictions(),
        [(2, RULES_PREDICTION_TICK)],
        "the dash was predicted at the client's tick, as the engine's own activations are"
    );
    assert!(!abilities.has(RULES_DASH), "revoked");
    assert_eq!(world.get::<Possessed>(me).map(|p| p.player), Some(0));
    let director = world
        .resource::<ackee_engine::gameplay_cameras::CameraDirector>()
        .expect("started by the view target");
    assert_eq!(director.camera, Some(entities.camera));
    assert_eq!(director.director.target, Some(entities.rig.to_bits()));
    assert_eq!(director.director.shakes().len(), 1);
    assert_eq!(director.director.shakes()[0].desc.seed, 77);
    assert_eq!(
        director.director.shakes()[0].desc.frequency,
        12.0,
        "0 is the default"
    );
    let modifiers = director.director.modifiers();
    assert_eq!(modifiers.len(), 1);
    assert!(modifiers[0].leaving.is_some(), "blending out");
    let rig = world
        .get::<ackee_engine::gameplay_cameras::CameraRig>(entities.rig)
        .unwrap();
    assert_eq!(rig.rig.yaw, 30f32.to_radians());
    assert_eq!(rig.rig.pitch, (-10f32).to_radians());
    assert_eq!(
        ackee_engine::game_rules::persisted(world, "run.hard"),
        Some(ackee_engine::game_rules::PersistentValue::Bool(true))
    );
    ackee_engine::state_machines::update_state_machines(world);
    ackee_engine::abilities::play_cues(world);
    world
        .resource_mut::<ackee_engine::game_rules::Match>()
        .unwrap()
        .rules
        .phase = ackee_engine::game_rules::MatchPhase::Playing;
}

/// The cues the probes read in `middle`, oldest first, as they keep them.
pub fn rules_cues() -> std::string::String {
    format!(
        "{RULES_STRIKE}#1#Cue.Strike.Start#false;{RULES_STRIKE}#1#Cue.Strike.Swing#false;\
         {RULES_STRIKE}#1#Cue.Strike.End#false;{RULES_DASH}#1#{RULES_LONG_CUE}#true;"
    )
}

/// What `middle` answers.
pub fn game_rules_middle_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, I32, String, U32};
    vec![
        ("state_first", String("Idle".into())),
        ("sent", Bool(true)),
        ("cues", String(rules_cues())),
        ("cue_count", I32(4)),
        ("scored", Bool(true)),
        ("phase_playing", U32(3)),
        ("ada_score", I32(5)),
    ]
}

/// What `finish` answers, after the machine's next step.
pub fn game_rules_finish_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, String};
    vec![
        ("state_after", String("Alert".into())),
        ("stranger_state", Bool(true)),
    ]
}

/// `type_name`'s `begin`, `middle` and `finish` make every ABI 1.51 game rules call; both
/// probes must report the same.
pub fn check_game_rules(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entities = game_rules_world(host, world, &type_name.replace('.', "_"));
    host.add_script(world, entities.me, type_name).unwrap();
    give_rules_entities(host, world, &entities, type_name);
    for (function, want) in [
        ("begin", game_rules_begin_answers()),
        ("middle", game_rules_middle_answers()),
        ("finish", game_rules_finish_answers()),
    ] {
        let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
        let got = run(host, world, entities.me, type_name, function, &names);
        assert_answers(type_name, &got, &want);
        match function {
            "begin" => check_game_rules_begun(world, &entities),
            "middle" => ackee_engine::state_machines::update_state_machines(world),
            _ => {}
        }
    }
}

// ----- The mix desk (Phase 83) ----------------------------------------------------------------

/// The attenuation curve the mix desk probes find, registered for the process (curves are
/// process-wide, as project buses are); its number.
pub fn mix_desk_curve() -> u8 {
    ackee_audio::attenuation::register_curve("probe_muffled", &[(0.0, 1.0), (0.5, 0.2), (1.0, 0.0)])
        .unwrap()
}

/// A world with a value control bus `duck` (1 to start) and an envelope `swell`, the player's
/// settings and the null middleware with the engine's numbers. Returns the probe's entity.
pub fn mix_desk_world(world: &mut World) -> Entity {
    use ackee_audio::modulation::ModSource;
    let mut audio = ackee_audio::Audio::silent();
    audio.define_control("duck", ModSource::Value { initial: 1.0 }, Vec::new());
    audio.define_control(
        "swell",
        ModSource::Envelope {
            attack: 0.5,
            decay: 0.0,
            sustain: 1.0,
            release: 0.5,
            depth: 1.0,
            offset: 0.0,
        },
        Vec::new(),
    );
    world.insert_resource(audio);
    world.insert_resource(ackee_scene::EngineRequests::default());
    world.insert_resource(ackee_scene::PlayerSettings::default());
    ackee_engine::mix_desk::install_middleware(
        world,
        Box::new(ackee_engine::mix_desk::NullMiddleware::new(
            "the probes' world",
        )),
    );
    world.spawn_bundle((Transform::from_xyz(3.0, 0.0, 1.0),))
}

/// What `mix` answers: the curve's rolloff is `ACKEE_ROLLOFF_CURVE_BASE` plus its number;
/// handles 1 to 3 from the audio's counter, middleware numbers 1 and 2 from the engine's own.
pub fn mix_desk_answers(curve: u8) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32, U32};
    vec![
        ("has", Bool(true)),
        ("set", Bool(true)),
        ("set_wrong", Bool(false)),
        ("gated", Bool(true)),
        ("gate_wrong", Bool(false)),
        ("duck", F32(1.0)),
        ("no_control", Bool(true)),
        ("beat", U32(1)),
        ("beat_refused", U32(0)),
        ("curve", U32(16 + u32::from(curve))),
        ("no_curve", Bool(true)),
        ("hum", U32(2)),
        ("click", U32(3)),
        ("shaped", Bool(true)),
        ("shape_refused", Bool(true)),
        ("binaural", Bool(true)),
        ("posted", U32(1)),
        ("global", U32(2)),
        ("no_post", Bool(true)),
    ]
}

/// The requests `mix` posts, in order.
pub fn mix_desk_requests(entity: Entity, curve: u8) -> Vec<ackee_scene::AudioRequest> {
    use ackee_scene::{AudioRequest, SoundShapeRequest};
    vec![
        AudioRequest::ControlSet {
            name: "duck".into(),
            value: 0.5,
        },
        AudioRequest::ControlGate {
            name: "swell".into(),
            on: true,
        },
        AudioRequest::Quantized {
            handle: 1,
            bus: 1,
            path: "sounds/hit.wav".into(),
            volume: 0.8,
            quantize: 2,
        },
        AudioRequest::PlayAt {
            handle: 2,
            bus: 2,
            path: "sounds/hum.ogg".into(),
            position: [0.0, 0.0, -4.0],
            volume: 0.5,
            min_distance: 1.0,
            max_distance: 50.0,
            rolloff: 16 + curve,
            looping: true,
        },
        AudioRequest::PlayAt {
            handle: 3,
            bus: 2,
            path: "sounds/click.wav".into(),
            position: [0.0; 3],
            volume: 1.0,
            min_distance: 2.0,
            max_distance: 20.0,
            rolloff: 2,
            looping: false,
        },
        AudioRequest::Shape {
            handle: 2,
            shape: SoundShapeRequest::Box {
                half_extents: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        },
        AudioRequest::Hrtf(true),
        AudioRequest::MiddlewarePost {
            id: 1,
            event: "event:/Hum".into(),
            entity: Some(entity),
        },
        AudioRequest::MiddlewarePost {
            id: 2,
            event: "event:/Music".into(),
            entity: None,
        },
        AudioRequest::MiddlewareParameter {
            name: "Speed".into(),
            value: 0.25,
            entity: Some(entity),
        },
        AudioRequest::MiddlewareStop { id: 1, fade: 0.5 },
    ]
}

/// Applies the frame's requests as the engine does at the end of a frame, then places
/// middleware's objects, and checks what reached the record, the settings and the middleware.
pub fn apply_mix_desk(world: &mut World, entity: Entity, curve: u8) {
    use ackee_engine::mix_desk::{AudioMiddleware, MiddlewareCall, MiddlewareObjects};
    let requests = std::mem::take(
        &mut world
            .resource_mut::<ackee_scene::EngineRequests>()
            .unwrap()
            .audio,
    );
    ackee_engine::audio::apply_requests(world, std::path::Path::new(""), requests);
    ackee_engine::mix_desk::update_middleware(world);
    let audio = world.resource::<ackee_audio::Audio>().unwrap();
    let frame = audio.frame();
    let curve_name = ackee_audio::attenuation::curve_name(curve).unwrap();
    let lines = audio.event_lines(std::path::Path::new(""));
    let want = [
        format!("control duck set 0.5 frame {frame}"),
        format!("control swell gate on frame {frame}"),
        format!("quantized 1 ambience sounds/hit.wav 0.8 bar frame {frame}"),
    ];
    assert_eq!(lines[..3], want, "{lines:?}");
    assert!(
        lines[3].contains(&format!("curve:{curve_name}")),
        "the hum falls by the curve: {lines:?}"
    );
    assert!(lines[4].contains("logarithmic"), "{lines:?}");
    assert!(lines[5].starts_with("spatial 2 shape box"), "{lines:?}");
    assert_eq!(
        lines.len(),
        6,
        "headphones and middleware are not lines: {lines:?}"
    );
    assert_eq!(
        audio.modulation().get("duck").map(|bus| bus.value()),
        Some(0.5)
    );
    assert!(audio.hrtf());
    let settings = world.resource::<ackee_scene::PlayerSettings>().unwrap();
    assert_eq!(settings.values.get("audio.hrtf"), Some(&1.0));
    let object = entity.to_bits();
    let middleware = world.resource::<AudioMiddleware>().unwrap();
    assert_eq!(
        middleware.0.calls(),
        [
            MiddlewareCall::Post {
                event: "event:/Hum".into(),
                object,
            },
            MiddlewareCall::Post {
                event: "event:/Music".into(),
                object: 0,
            },
            MiddlewareCall::Parameter {
                name: "Speed".into(),
                value: 0.25,
                object,
            },
            MiddlewareCall::Stop {
                playing: 1,
                fade: 0.5,
            },
        ]
    );
    let objects = world.resource::<MiddlewareObjects>().unwrap();
    assert_eq!(
        objects.objects.iter().collect::<Vec<_>>(),
        [(&object, &entity)],
        "the entity is placed every frame"
    );
}

/// `type_name`'s `mix` makes every ABI 1.51 mix desk call; both probes must post the same
/// requests and answer the same, and the engine must do the same with them.
pub fn check_mix_desk(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let curve = mix_desk_curve();
    let entity = mix_desk_world(world);
    host.add_script(world, entity, type_name).unwrap();
    let want = mix_desk_answers(curve);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, entity, type_name, "mix", &names);
    assert_answers(type_name, &got, &want);
    assert_eq!(
        world
            .resource::<ackee_scene::EngineRequests>()
            .unwrap()
            .audio,
        mix_desk_requests(entity, curve),
        "{type_name}"
    );
    apply_mix_desk(world, entity, curve);
}

// ----- Splines (Phase 78b) --------------------------------------------------------------------

/// The road the spline probes follow: three points, the last with a handle and a banked roll,
/// open, as a scene's `spline` section gives them.
pub fn spline_road() -> ackee_scene::level_design::SplineDesc {
    use ackee_scene::level_design::{SplineDesc, SplinePointDesc};
    let point = |position: [f32; 3]| SplinePointDesc {
        position,
        handle: None,
        roll: 0.0,
    };
    SplineDesc {
        points: vec![
            point([0.0, 0.0, 0.0]),
            point([6.0, 0.0, 0.0]),
            SplinePointDesc {
                position: [10.0, 1.0, -6.0],
                handle: Some([0.0, 0.0, -2.0]),
                roll: 10.0,
            },
        ],
        ..Default::default()
    }
}

/// A road whose curve is turned a quarter about Y, doubled in size and moved to (10, 0, 0),
/// and a rock without a spline, with the engine's bridges on `host`. Returns (road, rock).
pub fn splines_world(host: &mut ScriptHost, world: &mut World) -> (Entity, Entity) {
    use ackee_core::math::{Quat, Vec3};
    let curve = ackee_engine::splines::spline_curve(&spline_road()).unwrap();
    let transform = Transform {
        translation: Vec3::new(10.0, 0.0, 0.0),
        rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        scale: Vec3::splat(2.0),
    };
    let road = world.spawn_bundle((transform, ackee_engine::splines::SplinePath::new(curve)));
    let rock = world.spawn_bundle((Transform::default(),));
    ackee_engine::character_api::install(host);
    (road, rock)
}

/// What `ramble` answers: the engine's own answers for the road, which are the curve carried
/// through its transform (twice as long; it starts where its transform puts its first point).
pub fn splines_answers(world: &World, road: Entity) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32, Vec3 as V};
    use ackee_core::math::Vec3;
    use ackee_engine::splines;
    let length = splines::length(world, road).unwrap();
    let local = ackee_engine::splines::spline_curve(&spline_road())
        .unwrap()
        .length() as f32;
    assert!((length - 2.0 * local).abs() < 1e-3, "{length} {local}");
    let frame = splines::sample(world, road, 5.0).unwrap();
    let start = splines::sample(world, road, -3.0).unwrap().position;
    assert_eq!(start, Vec3::new(10.0, 0.0, 0.0), "clamped to the start");
    assert!((frame.forward.length() - 1.0).abs() < 1e-5);
    let nearest = splines::nearest(world, road, Vec3::new(12.0, 0.0, -5.0)).unwrap();
    assert!(nearest > 0.0 && nearest < length);
    vec![
        ("has", Bool(true)),
        ("length", F32(length)),
        ("no_length", Bool(true)),
        ("at", V(frame.position.to_array())),
        ("forward", V(frame.forward.to_array())),
        ("right", V(frame.right.to_array())),
        ("up", V(frame.up.to_array())),
        ("start", V(start.to_array())),
        ("no_frame", Bool(true)),
        ("nan_refused", Bool(true)),
        ("nearest", F32(nearest)),
        ("no_nearest", Bool(true)),
    ]
}

/// `type_name`'s `ramble` makes every ABI 1.51 spline call; both probes must answer what the
/// engine answers.
pub fn check_splines(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let (road, rock) = splines_world(host, world);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    for (name, entity) in [("road", road), ("rock", rock)] {
        host.set_property(
            world,
            me,
            type_name,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap_or_else(|e| panic!("{type_name}.{name}: {e}"));
    }
    let want = splines_answers(world, road);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "ramble", &names);
    assert_answers(type_name, &got, &want);
}

// ----- Animators (Phase 80) -------------------------------------------------------------------

/// A machine that swings while `attacking` holds.
const ANIMATORS_MACHINE: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [(name: "attacking", type: "bool")],
    state_machines: [(
        name: "Combat",
        entry: "Ready",
        states: [(name: "Ready", pose: "ReadyPose"), (name: "Attack", pose: "AttackPose")],
        transitions: [
            (from: "Ready", to: "Attack", condition: "Attacking", duration: 0.0),
            (from: "Attack", to: "Ready", condition: "NotAttacking", duration: 0.0),
        ],
    )],
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
            (id: 2, key: "anim.StateMachine", pos: (280.0, 120.0), settings: {"machine": "Combat"}),
            (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
        ],
        links: [(from: (1, "then"), to: (3, "exec")), (from: (2, "Pose"), to: (3, "Pose"))],
    )],
    functions: [
        (
            name: "ReadyPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Ready"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [(from: (1, "then"), to: (3, "exec")), (from: (2, "Pose"), to: (3, "Pose"))],
        ),
        (
            name: "AttackPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Swing"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [(from: (1, "then"), to: (3, "exec")), (from: (2, "Pose"), to: (3, "Pose"))],
        ),
        (
            name: "Attacking",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.attacking", pos: (160.0, 120.0)),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [(from: (1, "then"), to: (3, "exec")), (from: (2, "Value"), to: (3, "Result"))],
        ),
        (
            name: "NotAttacking",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.attacking", pos: (160.0, 120.0)),
                (id: 3, key: "logic.Not", pos: (320.0, 120.0)),
                (id: 4, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "Value")),
                (from: (3, "Result"), to: (4, "Result")),
            ],
        ),
    ],
)"#;

/// A motion-matching node over three clips, following the entity.
const ANIMATORS_MATCHING: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
            (id: 2, key: "anim.MotionMatch", pos: (240.0, 120.0), settings: {"clips": ["March", "Stand", {"clip": "Start", "looping": false}]}, pins: {"FromController": true}),
            (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
        ],
        links: [(from: (1, "then"), to: (3, "exec")), (from: (2, "Pose"), to: (3, "Pose"))],
    )],
)"#;

/// The swing's windows and glow, a guard layer, root motion on (so a warp may be set).
const ANIMATORS_HERO: &str = r#"(
    model: "models/human.glb",
    animation_graph: Some("hero.animgraph.ron"),
    root_motion: true,
    notify_states: {"Swing": [(name: "Hit", begin: 0.2, end: 0.45), (name: "Trail", begin: 0.1, end: 0.9)]},
    curves: {"Swing": [(name: "Glow", keys: [(time: 0.0, value: 0.0, mode: Linear), (time: 1.0, value: 1.0, mode: Linear)])]},
    layers: {"Guarded": {"Ready": "Guard"}},
)"#;

/// A swinging hero 0.5 s into its swing, a character choosing its clips by motion matching, and
/// a rock; the bridge installed.
pub fn animators_world(host: &mut ScriptHost, world: &mut World) -> (Entity, Entity, Entity) {
    use ackee_core::math::{Quat, Vec3};
    use ackee_engine::animation_graph::{AnimationGraph, ParameterValue, update_animation_graphs};
    use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes};
    use ackee_engine::asset::export_glb;
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi151-animators")
        .join(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("skinned");
    let held = |name: &str, joint: &str, degrees: f32| AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: skeleton.joint_index(joint).unwrap(),
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![Quat::from_rotation_x(degrees.to_radians()); 2]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    let hips = skeleton.joint_index("hips").unwrap();
    let march = AnimationClip {
        name: "March".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: hips,
            times: vec![0.0, 1.0],
            values: Keyframes::Translation(vec![
                Vec3::new(0.0, 0.95, 0.0),
                Vec3::new(0.0, 0.95, -2.0),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    model.animations.extend([
        held("Ready", "rightUpperArm", 10.0),
        held("Guard", "rightUpperArm", 35.0),
        held("Swing", "rightUpperArm", 70.0),
        held("Stand", "leftUpperArm", 40.0),
        held("Start", "leftUpperArm", 20.0),
        march,
    ]);
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    for (path, text) in [
        ("hero.animgraph.ron", ANIMATORS_MACHINE),
        ("matcher.animgraph.ron", ANIMATORS_MATCHING),
        ("hero.character.ron", ANIMATORS_HERO),
        (
            "matcher.character.ron",
            r#"(model: "models/human.glb", animation_graph: Some("matcher.animgraph.ron"))"#,
        ),
    ] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let scene = r#"(entities: [
        (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
        (name: Some("Matcher"), transform: (translation: (4.0, 0.0, 0.0)), character: Some((asset: "matcher.character.ron"))),
    ])"#;
    let file = ackee_scene::format::SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    ackee_engine::game::spawn_scene(world, &file, &dir).unwrap();
    let hero = named(world, "Hero");
    let matcher = named(world, "Matcher");
    let rock = world.spawn_bundle((Transform::default(),));
    assert!(
        world
            .get_mut::<AnimationGraph>(hero)
            .unwrap()
            .set("attacking", &ParameterValue::Bool(true))
    );
    for _ in 0..31 {
        update_animation_graphs(world);
    }
    ackee_engine::character_api::install(host);
    (hero, matcher, rock)
}

/// What `observe` answers: the engine's own curve and windows, every change made and undone.
pub fn observe_answers(world: &World, hero: Entity) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32};
    use ackee_engine::animation_graph as graphs;
    let glow = graphs::curve(world, hero, "Glow").expect("the swing's glow");
    assert!(glow > 0.4 && glow < 0.6, "{glow}");
    let trail = graphs::notify_active(world, hero, "Trail");
    let hit = graphs::notify_active(world, hero, "Hit");
    assert!(
        trail && !hit,
        "half way through the swing: inside the trail, past the hit"
    );
    vec![
        ("has", Bool(true)),
        ("glow", F32(glow)),
        ("no_curve", Bool(true)),
        ("rock_no_curve", Bool(true)),
        ("trail_open", Bool(trail)),
        ("hit_open", Bool(hit)),
        ("linked", Bool(true)),
        ("link_refused", Bool(true)),
        ("unlinked", Bool(true)),
        ("unlink_refused", Bool(true)),
        ("warped", Bool(true)),
        ("warp_refused", Bool(true)),
        ("cleared", Bool(true)),
        ("clear_refused", Bool(true)),
        ("has_swing", Bool(true)),
        ("no_fly", Bool(true)),
        ("rock_no_clip", Bool(true)),
        ("first_match", Bool(false)),
    ]
}

/// What `read_match` answers, a tick after `observe` started the matcher's record: the engine's
/// own choice.
pub fn match_answers(world: &World, matcher: Entity) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32, String};
    let graph = world
        .get::<ackee_engine::animation_graph::AnimationGraph>(matcher)
        .unwrap();
    assert!(graph.records_debug(), "the first ask started the record");
    let choice = graph.match_choice().expect("a choice on the recorded tick");
    vec![
        ("matched", Bool(true)),
        ("match_clip", String(choice.clip)),
        ("match_time", F32(choice.time)),
        ("match_cost", F32(choice.cost)),
        ("match_searched", Bool(choice.searched)),
        ("match_switched", Bool(choice.switched)),
        ("hero_no_match", Bool(true)),
    ]
}

/// `type_name`'s `observe` and, a tick later, `read_match` make every ABI 1.51 animators' call;
/// both probes must answer what the engine answers, and leave the hero as it was.
pub fn check_animators(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let (hero, matcher, rock) = animators_world(host, world);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    for (name, entity) in [("hero", hero), ("matcher", matcher), ("rock", rock)] {
        host.set_property(
            world,
            me,
            type_name,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap_or_else(|e| panic!("{type_name}.{name}: {e}"));
    }
    let want = observe_answers(world, hero);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "observe", &names);
    assert_answers(type_name, &got, &want);
    let graph = world
        .get::<ackee_engine::animation_graph::AnimationGraph>(hero)
        .unwrap();
    assert!(graph.linked_layers().is_empty() && graph.warps().is_empty());
    ackee_engine::animation_graph::update_animation_graphs(world);
    let want = match_answers(world, matcher);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "read_match", &names);
    assert_answers(type_name, &got, &want);
}

// ----- Procedural volumes (Phases 79c and 79d) --------------------------------------------------

const PROCEDURAL_MEADOW: &str = r#"(seed: 31, cell: 16.0, nodes: [
    (id: "grid", op: Grid(spacing: 2.0, jitter: 0.8)),
    (id: "patches", op: Noise(attribute: "n", scale: 20.0, octaves: 3), inputs: ["grid"]),
    (id: "dense", op: Density(attribute: Some("n")), inputs: ["patches"]),
    (id: "thin", op: Thin, inputs: ["dense"]),
    (id: "flowers", op: Spawn(place: [Prefab("prefabs/flower.ron")]), inputs: ["thin"]),
])"#;

/// A runtime volume (a meadow of flowers, two cells a frame) and a walker that is not one; the
/// bridge installed. Nothing is made until a cell is asked for: there are no streaming sources.
pub fn procedural_world(host: &mut ScriptHost, world: &mut World) -> (Entity, Entity) {
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi151-procedural")
        .join(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("pcg")).unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("pcg/meadow.pcg.ron"), PROCEDURAL_MEADOW).unwrap();
    std::fs::write(dir.join("prefabs/flower.ron"), "(mesh: Some(Sphere))").unwrap();
    let scene = r#"(entities: [
        (name: Some("Walker"), transform: (translation: (0.0, 1.0, 0.0))),
        (name: Some("Meadow"), procedural: Some((graph: "pcg/meadow.pcg.ron",
            half_extents: (120.0, 10.0, 24.0), runtime: true, budget: 2, radius: 24.0))),
    ])"#;
    let file = ackee_scene::format::SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    ackee_engine::game::spawn_scene(world, &file, &dir).unwrap();
    ackee_engine::character_api::install(host);
    (named(world, "Meadow"), named(world, "Walker"))
}

/// What `look` answers, from the engine's own cells and instances as they stand before it.
pub fn look_answers(world: &World, meadow: Entity) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, Entity as E, I32, U32, U64};
    use ackee_engine::procedural;
    let cells = procedural::cells(world, meadow).unwrap();
    assert_eq!(
        cells.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
        [(0, 0), (1, 0)]
    );
    let near = procedural::instances_near(
        world,
        meadow,
        ackee_core::math::Vec3::new(8.0, 0.0, 8.0),
        6.0,
    )
    .unwrap();
    assert!(near.len() > 2, "{}", near.len());
    let key = procedural::point_key(world, near[0]).unwrap();
    vec![
        ("cells", U32(2)),
        ("first_x", I32(0)),
        ("last_x", I32(1)),
        ("first_hash", U64(cells[0].1)),
        ("last_hash", U64(cells[1].1)),
        ("no_cells", Bool(true)),
        ("near", U32(near.len() as u32)),
        ("nearest", E(near[0].to_bits())),
        ("farthest", E(near[near.len() - 1].to_bits())),
        ("key", U64(key)),
        ("no_key", Bool(true)),
        ("removed", Bool(true)),
        ("remove_refused", Bool(true)),
        ("followed", Bool(true)),
        ("follow_refused", Bool(true)),
    ]
}

/// `type_name`'s `ask` and, after the engine made the cells, `look` make every ABI 1.51
/// procedural call; both probes must answer what the engine answers and leave the same behind.
pub fn check_procedural(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    use ackee_engine::procedural::{self, ProceduralCellRequests, ProceduralVolume};
    let (meadow, walker) = procedural_world(host, world);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    for (name, entity) in [("meadow", meadow), ("walker", walker)] {
        host.set_property(
            world,
            me,
            type_name,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap_or_else(|e| panic!("{type_name}.{name}: {e}"));
    }
    let got = run(
        host,
        world,
        me,
        type_name,
        "ask",
        &["has", "asked", "ask_refused"],
    );
    assert_answers(
        type_name,
        &got,
        &[
            ("has", PropertyValue::Bool(true)),
            ("asked", PropertyValue::Bool(true)),
            ("ask_refused", PropertyValue::Bool(true)),
        ],
    );
    assert_eq!(
        world.get::<ProceduralCellRequests>(meadow),
        Some(&ProceduralCellRequests(vec![(0, 0), (1, 0)]))
    );
    procedural::update_procedural(world);
    let want = look_answers(world, meadow);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "look", &names);
    assert_answers(type_name, &got, &want);
    // The nearest instance is gone with the callbacks, kept out by an edit, and the volume
    // follows the streaming sources again.
    let PropertyValue::Entity(nearest) = want[7].1 else {
        panic!()
    };
    let PropertyValue::U64(key) = want[9].1 else {
        panic!()
    };
    assert!(!world.is_alive(Entity::from_bits(nearest)), "despawned");
    let edits = &world.get::<ProceduralVolume>(meadow).unwrap().edits;
    assert!(edits.contains(&ackee_engine::pcg::edits::ProceduralEdit::Removed(key)));
    assert!(world.get::<ProceduralCellRequests>(meadow).is_none());
}

// ----- Spawning with values (Phase 91) ----------------------------------------------------------

/// A bolt prefab with `bolt_type` (one point of health), in a game's assets; the bridge installed.
pub fn spawn_with_world(host: &mut ScriptHost, world: &mut World, bolt_type: &str) {
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi151-spawn-with")
        .join(format!(
            "{}-{}",
            std::process::id(),
            bolt_type.replace('.', "-")
        ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("prefabs/bolt.ron"),
        format!(r#"(components: [(type: "{bolt_type}", properties: {{"hp": 1}})])"#),
    )
    .unwrap();
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    ackee_engine::character_api::install(host);
}

/// `quartermaster`'s `spawn` makes ABI 1.51's `prefab_spawn_with` call: the engine instantiates
/// the bolt at the end of the frame with the three fields set, and the bolt sees them when it
/// begins to play; three spawns are refused and queue nothing.
pub fn check_spawn_with(host: &mut ScriptHost, world: &mut World, quartermaster: &str, bolt: &str) {
    use PropertyValue::{Bool, F32, I32, String};
    spawn_with_world(host, world, bolt);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, quartermaster).unwrap();
    host.set_property(
        world,
        me,
        quartermaster,
        "bolt_type",
        String(bolt.to_owned()),
    )
    .unwrap();
    let got = run(
        host,
        world,
        me,
        quartermaster,
        "spawn",
        &["has", "no_type", "no_field", "wrong_value", "spawned"],
    );
    assert_answers(
        quartermaster,
        &got,
        &[
            ("has", Bool(true)),
            ("no_type", Bool(true)),
            ("no_field", Bool(true)),
            ("wrong_value", Bool(true)),
        ],
    );
    let PropertyValue::Entity(spawned) = got[4].1 else {
        panic!("{:?}", got[4])
    };
    let spawned = Entity::from_bits(spawned);
    assert!(world.is_alive(spawned));
    let requests = world.resource::<ackee_scene::EngineRequests>().unwrap();
    assert_eq!(
        requests.prefabs.len(),
        1,
        "the refused spawns queue nothing"
    );
    assert_eq!(requests.prefabs[0].transform.translation.x, 3.0);
    assert!(
        host.get_property(world, spawned, bolt, "hp").is_none(),
        "not yet"
    );
    spawn_and_begin(host, world);
    let field = |name: &str| host.get_property(world, spawned, bolt, name);
    for (name, value) in [
        ("dir_x", F32(0.5)),
        ("owner", String("ranger".into())),
        ("hp", I32(3)),
        ("seen_dir_x", F32(0.5)),
        ("seen_owner", String("ranger".into())),
        ("seen_hp", I32(3)),
    ] {
        assert_eq!(field(name), Some(value), "{bolt}.{name}");
    }
    assert!(
        world
            .resource::<ackee_script_host::PrefabOverrides>()
            .is_none_or(|waiting| waiting.0.is_empty())
    );
}

/// The engine's end of the frame (the prefab instantiated), then a script update (it begins to
/// play), with `host` in the world for the first as the engine has it.
pub fn spawn_and_begin(host: &mut ScriptHost, world: &mut World) {
    world.insert_resource(std::mem::replace(host, ScriptHost::new()));
    ackee_engine::game::process_requests(world);
    *host = world.remove_resource::<ScriptHost>().unwrap();
    host.update(world, 1.0 / 60.0);
}

// ----- Cinematics (Phase 81) --------------------------------------------------------------------

/// The probes' sequence: a lamp dimmed and moved over a second, sounds at 0.3 and 0.4 s (the
/// seek to 0.4 skips the first and plays the second), two shots and a fade in the second.
pub const CINEMATICS_SEQUENCE: &str = r#"(
    properties: [
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 100.0), (time: 1.0, value: 0.0),
        ]),
        (target: "Lamp", component: "Transform", field: "translation", keys: [
            (time: 0.0, value: [0.0, 2.0, 0.0]), (time: 1.0, value: [4.0, 2.0, 0.0]),
        ]),
    ],
    audio: [(time: 0.3, sound: "probe/skipped.wav"), (time: 0.4, sound: "probe/sought.wav")],
    shots: [
        (name: "wide", start: 0.0, end: 0.5, camera: "Wide"),
        (name: "close", start: 0.5, end: 1.0, camera: "Close"),
    ],
    fades: [(time: 0.5, seconds: 0.5, to: 1.0)],
)"#;

/// The entities of a cinematics world.
pub struct CineWorld {
    pub lamp: Entity,
    pub stand_in: Entity,
    pub rig: Entity,
    pub dir: std::path::PathBuf,
}

/// A lamp, its stand-in, two cameras and a cinematic rig looking at the lamp, in a game's assets
/// holding the probes' sequence (a directory of `tag`'s own); the bridges installed.
pub fn cinematics_world(host: &mut ScriptHost, world: &mut World, tag: &str) -> CineWorld {
    use ackee_engine::cine_cameras::CineCamera;
    use ackee_render::{Camera, PointLight};
    use ackee_scene::Name;
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi151-cinematics")
        .join(format!("{}-{}", std::process::id(), tag.replace('.', "-")));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("cutscenes")).unwrap();
    std::fs::write(
        dir.join("cutscenes/probe.sequence.ron"),
        CINEMATICS_SEQUENCE,
    )
    .unwrap();
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(ackee_scene::EngineRequests::default());
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    let light = |name: &str, x: f32| {
        (
            Name(name.into()),
            Transform::from_xyz(x, 2.0, 0.0),
            PointLight {
                intensity: 100.0,
                ..Default::default()
            },
        )
    };
    let lamp = world.spawn_bundle(light("Lamp", 0.0));
    let stand_in = world.spawn_bundle(light("Stand-in", 9.0));
    for (name, active) in [("Wide", true), ("Close", false)] {
        world.spawn_bundle((
            Name(name.into()),
            Transform::from_xyz(0.0, 1.0, 6.0),
            Camera {
                active,
                ..Default::default()
            },
        ));
    }
    let desc =
        ron::from_str(r#"(look_at: Some((target: "Lamp", offset: (0.0, 0.6, 0.0))))"#).unwrap();
    let rig = world.spawn_bundle((
        Name("Rig".into()),
        Transform::from_xyz(0.0, 1.6, 7.0),
        Camera {
            active: false,
            physical: Some(Default::default()),
            ..Default::default()
        },
        CineCamera::new(desc),
    ));
    ackee_engine::character_api::install(host);
    CineWorld {
        lamp,
        stand_in,
        rig,
        dir,
    }
}

/// Gives `type_name` on `me` the world's entities.
pub fn give_cinematics_entities(
    host: &mut ScriptHost,
    world: &mut World,
    me: Entity,
    type_name: &str,
    cine: &CineWorld,
) {
    for (name, entity) in [
        ("lamp", cine.lamp),
        ("stand_in", cine.stand_in),
        ("rig", cine.rig),
    ] {
        host.set_property(
            world,
            me,
            type_name,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap_or_else(|e| panic!("{type_name}.{name}: {e}"));
    }
}

/// `ticks` fixed ticks of the sequences and the take recorder, as the engine runs them.
pub fn cinematics_tick(world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        ackee_engine::sequences::play_sequences(world);
        ackee_engine::take_recorder::record_take(world);
    }
}

/// What `begin` answers.
pub fn cinematics_begin_answers() -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32, U32};
    vec![
        ("cut", U32(1)),
        ("shot", U32(2)),
        ("has", Bool(true)),
        ("no_path", Bool(true)),
        ("bound", Bool(true)),
        ("no_shot", Bool(true)),
        ("fade_before", F32(0.0)),
        ("rail_set", Bool(true)),
        ("arm_set", Bool(true)),
        ("rig_refused", Bool(true)),
        ("rail", F32(0.25)),
        ("no_rig", Bool(true)),
        ("looked", Bool(true)),
        ("focused", Bool(true)),
        ("focus_offset", F32(0.25)),
        ("look_refused", Bool(true)),
        ("recording", Bool(true)),
        ("record_refused", Bool(true)),
    ]
}

/// What `middle` answers six ticks on: the engine's own times and fade as they stand before it.
pub fn cinematics_middle_answers(world: &World) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32};
    use ackee_engine::sequences;
    let fade = sequences::fade(world);
    assert!(fade > 0.0, "the close shot fades: {fade}");
    vec![
        ("bind_late", Bool(true)),
        ("time_before", F32(sequences::time(world, 1).unwrap())),
        ("paused", Bool(true)),
        ("sought", Bool(true)),
        ("sought_time", F32(0.4)),
        ("seek_refused", Bool(true)),
        ("pause_refused", Bool(true)),
        ("shot_time", F32(sequences::time(world, 2).unwrap())),
        ("fade", F32(fade)),
    ]
}

/// What `finish` answers once the shot has ended.
pub fn cinematics_finish_answers(world: &World) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32};
    vec![
        ("shot_done", Bool(true)),
        ("held_time", F32(0.4)),
        ("resumed", Bool(true)),
        ("stop_refused", Bool(true)),
        ("stopped", Bool(true)),
        ("stop_again", Bool(true)),
        ("fade_after", F32(ackee_engine::sequences::fade(world))),
    ]
}

/// What the calls left in the engine: the bound sequence wrote the stand-in at 0.4 and played
/// only the sound at 0.4, the shot wrote the lamp to its end and cut to its camera, the rig holds
/// what it was given, and the take is a sequence file of the stand-in's moves.
pub fn check_cinematics_engine(world: &World, cine: &CineWorld) {
    use ackee_engine::cine_cameras::CineCamera;
    use ackee_engine::sequences;
    use ackee_render::{Camera, PointLight};
    let intensity = |e: Entity| world.get::<PointLight>(e).unwrap().intensity;
    let x = |e: Entity| world.get::<Transform>(e).unwrap().translation.x;
    assert!(
        (intensity(cine.stand_in) - 60.0).abs() < 1e-3,
        "{}",
        intensity(cine.stand_in)
    );
    assert!(
        (x(cine.stand_in) - 1.6).abs() < 1e-5,
        "{}",
        x(cine.stand_in)
    );
    assert_eq!(
        (intensity(cine.lamp), x(cine.lamp)),
        (0.0, 4.0),
        "the shot's end"
    );
    let sounds: Vec<&str> = world
        .resource::<ackee_scene::EngineRequests>()
        .unwrap()
        .sounds
        .iter()
        .map(|(s, _)| s.as_str())
        .collect();
    assert_eq!(sounds, ["probe/sought.wav"]);
    let active: Vec<&str> = world
        .query_ref::<(&ackee_scene::Name, &Camera)>()
        .filter(|(_, c)| c.active)
        .map(|(n, _)| n.0.as_str())
        .collect();
    assert_eq!(active, ["Close"]);
    let playing = &world.resource::<sequences::Sequences>().unwrap().playing;
    assert_eq!(playing.len(), 1);
    assert!(!playing[0].paused, "let go");
    assert_eq!(sequences::time(world, 1), Some(0.4));
    let rig = world.get::<CineCamera>(cine.rig).unwrap();
    assert_eq!(
        (rig.controls.rail_position, rig.controls.crane_arm),
        (0.25, 3.0)
    );
    let look = rig.desc.look_at.as_ref().unwrap();
    assert_eq!(
        (look.target.as_str(), look.offset, look.lag),
        ("Stand-in", [0.0, 0.6, 0.0], 0.5)
    );
    let focus = rig.desc.focus.as_ref().unwrap();
    assert_eq!(
        (focus.target.as_str(), focus.offset, focus.lag),
        ("Stand-in", 0.25, 0.1)
    );
    assert!(
        world
            .resource::<ackee_engine::take_recorder::TakeRecorder>()
            .is_none()
    );
    let take =
        ackee_scene::format::SequenceDesc::load(&cine.dir.join("saves/takes/probe.sequence.ron"))
            .unwrap();
    let tracks: Vec<(&str, &str, usize)> = take
        .properties
        .iter()
        .map(|t| (t.target.as_str(), t.field.as_str(), t.keys.len()))
        .collect();
    assert_eq!(
        tracks,
        [("Stand-in", "translation", 37)],
        "the start and 36 ticks"
    );
    assert!(!cine.dir.join("escape.sequence.ron").exists());
}

/// `type_name`'s `begin`, `middle` and `finish` make every ABI 1.51 cinematics call; both probes
/// must answer what the engine answers and leave the same behind.
pub fn check_cinematics(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let cine = cinematics_world(host, world, type_name);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    give_cinematics_entities(host, world, me, type_name, &cine);
    let want = cinematics_begin_answers();
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "begin", &names);
    assert_answers(type_name, &got, &want);
    cinematics_tick(world, 6);
    let want = cinematics_middle_answers(world);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "middle", &names);
    assert_answers(type_name, &got, &want);
    cinematics_tick(world, 30);
    let want = cinematics_finish_answers(world);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "finish", &names);
    assert_answers(type_name, &got, &want);
    check_cinematics_engine(world, &cine);
}

// ----- UI designer (Phase 82) -------------------------------------------------------------------

/// The layout the designer probes open, and what its play button says once the file changed.
pub const DESIGNED: &str = "ui/parity.ui.ron";
pub const RELOADED_LABEL: &str = "Start the game";
/// How long each scripted frame is: exact in binary, so every language moves the same bits.
pub const DESIGNER_DT: f32 = 0.0625;
/// The scripted frames of the designer probes' run of the parity layout, and the frame before
/// which its file is changed (the hot reload).
pub const DESIGNER_FRAMES: usize = 7;
pub const DESIGNER_RELOAD_FRAME: usize = 5;
/// The ids the probes report the firing of, in their order.
pub const DESIGNER_IDS: [&str; 7] = [
    "tabs",
    "play",
    "subtitles",
    "volume",
    "difficulty",
    "name",
    "pick",
];
pub const DESIGNER_SCREEN_IDS: [&str; 3] = ["play", "options", "quit"];
pub const DESIGNER_SCREEN_FRAMES: usize = 4;

fn layouts_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/layouts")
}

/// A fresh asset directory for one run (`name`): the layout tests' parity layout, menu and
/// modal confirmation under `ui/`, and `ui/binary.ui.ron`, which is not UTF-8.
pub fn ui_designer_assets(name: &str) -> std::path::PathBuf {
    let dir = super::workspace_root()
        .join("target")
        .join("ackee-test-ui-designer")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    for layout in ["parity", "menu", "confirm"] {
        std::fs::copy(
            layouts_dir().join(format!("{layout}.ui.ron")),
            dir.join("ui").join(format!("{layout}.ui.ron")),
        )
        .unwrap();
    }
    std::fs::write(dir.join("ui/binary.ui.ron"), [0xff, 0xfe, b'(', b')']).unwrap();
    dir
}

/// What the designer probes' world holds: the game's files at `dir` (through the engine's own
/// bridge), a 1280 by 720 UI screen and a clock.
pub fn ui_designer_world(host: &mut ScriptHost, world: &mut World, dir: &std::path::Path) {
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.to_path_buf(),
        scene: std::path::PathBuf::new(),
        save_dir: dir.join("saves"),
    });
    ackee_engine::character_api::install(host);
    world.insert_resource(ackee_core::Time::default());
    world.insert_resource(ackee_scene::ui::UiCanvas::default());
}

/// Frame `frame`'s input (a key pressed: Down, Enter, Right, Escape, ...) and its clock.
pub fn ui_designer_input(
    world: &mut World,
    frame: usize,
    keys: &[Option<ackee_platform::KeyCode>],
) {
    let mut input = ackee_platform::Input::default();
    if let Some(Some(key)) = keys.get(frame) {
        input.set_key(*key, true);
    }
    world.insert_resource(input);
    world
        .resource_mut::<ackee_core::Time>()
        .unwrap()
        .update_with_delta(std::time::Duration::from_secs_f32(DESIGNER_DT));
}

/// The parity layout's scripted keys, frame by frame.
pub fn designer_keys() -> Vec<Option<ackee_platform::KeyCode>> {
    use ackee_platform::KeyCode;
    vec![
        None,
        Some(KeyCode::ArrowDown),
        Some(KeyCode::Enter),
        Some(KeyCode::ArrowDown),
        Some(KeyCode::Escape),
        Some(KeyCode::Enter),
        None,
    ]
}

/// The stack of screens' scripted keys: Escape closes the confirmation, Enter plays.
pub fn designer_screen_keys() -> Vec<Option<ackee_platform::KeyCode>> {
    use ackee_platform::KeyCode;
    vec![
        None,
        Some(KeyCode::Escape),
        Some(KeyCode::Escape),
        Some(KeyCode::Enter),
    ]
}

/// What was drawn since the last call (the UI commands and the widgets told to a screen
/// reader), as `Debug` prints them, and gone from the canvas.
pub fn take_ui_draws(world: &mut World) -> String {
    let canvas = world
        .resource_mut::<ackee_scene::ui::UiCanvas>()
        .expect("a canvas");
    let commands = std::mem::take(&mut canvas.commands);
    let accessible = std::mem::take(&mut canvas.accessible);
    format!("{commands:?}\n{accessible:?}")
}

/// The parity layout written again with its play button's label changed: the designer saving.
pub fn designer_save(dir: &std::path::Path) {
    let path = dir.join(DESIGNED);
    let text = std::fs::read_to_string(&path).unwrap();
    let changed = text.replace(
        r#"Button(label: "Play")"#,
        &format!(r#"Button(label: "{RELOADED_LABEL}")"#),
    );
    assert_ne!(text, changed);
    std::fs::write(&path, changed).unwrap();
}

/// What the probes' `open` answers.
pub fn ui_designer_open_answers(text_length: u32) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F64, String, U32, U64};
    vec![
        ("text_length", U32(text_length)),
        ("missing", Bool(true)),
        ("escape", Bool(true)),
        ("binary", Bool(true)),
        ("generation", U64(1)),
        ("no_generation", Bool(true)),
        ("loaded", Bool(true)),
        ("no_load", Bool(true)),
        ("layout", U32(1)),
        ("no_layout", Bool(true)),
        ("set_all", Bool(true)),
        ("set_refused", Bool(true)),
        ("themed", Bool(true)),
        ("played", Bool(true)),
        ("no_animation", Bool(true)),
        ("went", Bool(true)),
        ("no_state", Bool(true)),
        ("number", F64(1234.0)),
        ("no_number", Bool(true)),
        ("text", String("Ada".into())),
    ]
}

/// What each frame of the parity layout's run fires (the probes' reports) and whether back was
/// asked for: Down moves the focus to the subtitles' toggle and Enter turns them off; Down moves
/// on to the volume's slider; Escape asks to go back; Enter on a slider fires nothing.
pub fn designer_frame_answers(frame: usize) -> (String, bool) {
    let fired = if frame == 2 { "subtitles" } else { "" };
    (fired.to_owned(), frame == 4)
}

fn property_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::String(s) => s.clone(),
        other => panic!("not text: {other:?}"),
    }
}

/// `type_name`'s `open`, `draw_local`, `draw_engine`, `reload` and `screens_*` (see the Rust
/// probe's `Designer`): every answer, and the engine's layouts and screens drawing exactly what
/// the probe's SDK draws, frame by frame, through a hot reload. Returns the draws, frame by
/// frame (the parity layout's, then the screens'), for the graph probe to be held to.
pub fn check_ui_designer(
    host: &mut ScriptHost,
    world: &mut World,
    type_name: &str,
    name: &str,
) -> Vec<String> {
    let dir = ui_designer_assets(name);
    ui_designer_world(host, world, &dir);
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    let text_length = std::fs::metadata(dir.join(DESIGNED)).unwrap().len() as u32;
    let want = ui_designer_open_answers(text_length);
    let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
    let got = run(host, world, me, type_name, "open", &names);
    assert_answers(type_name, &got, &want);
    assert_eq!(take_ui_draws(world), "[]\n[]", "nothing drawn by opening");
    let keys = designer_keys();
    let mut draws = Vec::new();
    for frame in 0..DESIGNER_FRAMES {
        if frame == DESIGNER_RELOAD_FRAME {
            designer_save(&dir);
            let got = run(
                host,
                world,
                me,
                type_name,
                "reload",
                &["reloaded", "generation_after", "reload_again"],
            );
            assert_answers(
                type_name,
                &got,
                &[
                    ("reloaded", PropertyValue::Bool(true)),
                    ("generation_after", PropertyValue::U64(2)),
                    ("reload_again", PropertyValue::Bool(false)),
                ],
            );
        }
        ui_designer_input(world, frame, &keys);
        host.call_function(
            world,
            me,
            type_name,
            "draw_local",
            &[PropertyValue::F32(DESIGNER_DT)],
        )
        .unwrap_or_else(|e| panic!("{type_name}.draw_local: {e}"));
        let local = take_ui_draws(world);
        let got_local = run(
            host,
            world,
            me,
            type_name,
            "draw_engine",
            &[
                "local_fired",
                "local_back",
                "local_subtitles",
                "engine_fired",
                "engine_back",
                "engine_subtitles",
            ],
        );
        let engine = take_ui_draws(world);
        assert!(local.len() > 100, "{type_name} frame {frame}: {local}");
        assert_eq!(
            engine, local,
            "{type_name} frame {frame}: the engine's layout draws what the SDK's draws"
        );
        let value = |n: &str| got_local.iter().find(|(k, _)| k == n).unwrap().1.clone();
        assert_eq!(value("engine_fired"), value("local_fired"), "frame {frame}");
        assert_eq!(value("engine_back"), value("local_back"), "frame {frame}");
        assert_eq!(
            value("engine_subtitles"),
            value("local_subtitles"),
            "frame {frame}"
        );
        let (fired, back) = designer_frame_answers(frame);
        assert_eq!(
            property_text(&value("engine_fired")),
            fired,
            "frame {frame}"
        );
        assert_eq!(
            value("engine_back"),
            PropertyValue::Bool(back),
            "frame {frame}"
        );
        assert_eq!(
            local.contains(RELOADED_LABEL),
            frame >= DESIGNER_RELOAD_FRAME,
            "{type_name} frame {frame}: the reloaded label"
        );
        draws.push(local);
    }
    let layouts = world.resource::<ackee_script_host::UiLayouts>().unwrap();
    assert_eq!(layouts.handles(), [1]);
    assert_eq!(
        layouts.get(1).unwrap().generation,
        2,
        "the engine's layout reloaded"
    );
    draws.extend(check_designer_screens(host, world, me, type_name));
    draws
}

/// The stack of screens: a menu under a modal confirmation on the probe SDK's `Screens` and on
/// the engine's, drawing the same, Escape closing the confirmation and not the menu.
fn check_designer_screens(
    host: &mut ScriptHost,
    world: &mut World,
    me: Entity,
    type_name: &str,
) -> Vec<String> {
    use PropertyValue::{Bool, String, U32};
    let got = run(
        host,
        world,
        me,
        type_name,
        "screens_open",
        &["menu", "confirm", "pushed", "push_refused", "top"],
    );
    assert_answers(
        type_name,
        &got,
        &[
            ("menu", U32(2)),
            ("confirm", U32(3)),
            ("pushed", Bool(true)),
            ("push_refused", Bool(true)),
            ("top", String("confirm".into())),
        ],
    );
    assert_eq!(
        world
            .resource::<ackee_script_host::UiLayouts>()
            .unwrap()
            .screens(),
        ["menu", "confirm"]
    );
    let keys = designer_screen_keys();
    let mut draws = Vec::new();
    for frame in 0..DESIGNER_SCREEN_FRAMES {
        ui_designer_input(world, frame, &keys);
        let local_answers = run(
            host,
            world,
            me,
            type_name,
            "screens_local",
            &["local_closed", "local_fired"],
        );
        let local = take_ui_draws(world);
        let engine_answers = run(
            host,
            world,
            me,
            type_name,
            "screens_engine",
            &["engine_back", "top_after", "engine_fired"],
        );
        let engine = take_ui_draws(world);
        assert_eq!(
            engine, local,
            "{type_name} screens frame {frame}: the engine's stack draws what the SDK's draws"
        );
        let value = |answers: &[(std::string::String, PropertyValue)], n: &str| {
            answers.iter().find(|(k, _)| k == n).unwrap().1.clone()
        };
        let closed = property_text(&value(&local_answers, "local_closed"));
        assert_eq!(
            closed,
            if frame == 1 { "confirm" } else { "" },
            "frame {frame}"
        );
        assert_eq!(
            value(&engine_answers, "engine_back"),
            Bool(frame == 1),
            "frame {frame}"
        );
        assert_eq!(
            property_text(&value(&engine_answers, "top_after")),
            if frame == 0 { "confirm" } else { "menu" },
            "frame {frame}"
        );
        assert_eq!(
            value(&engine_answers, "engine_fired"),
            value(&local_answers, "local_fired"),
            "frame {frame}"
        );
        assert_eq!(
            property_text(&value(&engine_answers, "engine_fired")),
            if frame == 3 { "play" } else { "" },
            "frame {frame}"
        );
        draws.push(local);
    }
    let got = run(
        host,
        world,
        me,
        type_name,
        "screens_close",
        &[
            "popped",
            "pop_empty",
            "top_none",
            "closed_on_stack",
            "close_again",
        ],
    );
    assert_answers(
        type_name,
        &got,
        &[
            ("popped", Bool(true)),
            ("pop_empty", Bool(true)),
            ("top_none", Bool(true)),
            ("closed_on_stack", Bool(true)),
            ("close_again", Bool(true)),
        ],
    );
    let layouts = world.resource::<ackee_script_host::UiLayouts>().unwrap();
    assert!(layouts.screens().is_empty());
    assert_eq!(
        layouts.handles(),
        [1],
        "the menu and the confirmation closed"
    );
    draws
}

// ----- Low latency (ADR 0126) -----------------------------------------------------------------

/// Gives the world a headless renderer, whose low latency mode has no technology because it
/// draws to no window. False (with a message) where there is no GPU, unless
/// `ACKEE_REQUIRE_GPU=1`.
pub fn low_latency_world(world: &mut World) -> bool {
    use ackee_render::{RenderError, Renderer};
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return false;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    ackee_render::insert_renderer(world, renderer);
    true
}

/// Gives the world's renderer a driver's low latency mode (the renderer's fake one, which
/// answers as NVIDIA Reflex), with one frame presented and the driver's report of two whole
/// frames read.
pub fn drive_low_latency(world: &mut World) {
    use ackee_render::low_latency::fake::FakeLatency;
    use ackee_render::low_latency::{FrameTimings, LatencyMarker};
    use std::sync::Arc;
    let fake = Arc::new(FakeLatency::default());
    let latency = ackee_render::LowLatency::with_backend(Box::new(Arc::clone(&fake)));
    let frame = latency.begin_frame();
    latency.mark(LatencyMarker::InputSample, frame);
    latency.mark(LatencyMarker::PresentEnd, frame);
    let timed = |frame: u64, base: u64, gpu: u64| FrameTimings {
        frame,
        input_sample: base + 50,
        simulation_start: base,
        simulation_end: base + 2_000,
        render_submit_start: base + 2_000,
        render_submit_end: base + 5_000,
        present_start: base + 5_000,
        present_end: base + 5_500,
        driver_start: base + 2_100,
        driver_end: base + 5_600,
        os_render_queue_start: base + 2_200,
        os_render_queue_end: base + 6_000,
        gpu_render_start: base + 2_300,
        gpu_render_end: base + gpu,
    };
    fake.set_timings(vec![
        timed(7, 1_000_000, 9_000),
        timed(8, 1_016_000, 11_000),
    ]);
    latency.read_driver_report();
    world
        .resource_mut::<ackee_render::Renderer>()
        .unwrap()
        .set_low_latency(latency);
}

/// The mode the world's renderer was asked for, as the ABI numbers it.
pub fn low_latency_mode(world: &World) -> u32 {
    world
        .resource::<ackee_render::Renderer>()
        .unwrap()
        .low_latency()
        .mode()
        .index()
}

/// What `pace` answers, asked of the engine before the probe runs: the technology's name and
/// the reason there is none, the mode before the probe sets it to on (1) and to boost (2), and
/// the report, whose driver figures are zero where the driver has reported nothing.
pub fn low_latency_answers(world: &World) -> Vec<(&'static str, PropertyValue)> {
    use PropertyValue::{Bool, F32, String, U32, U64};
    let latency = world
        .resource::<ackee_render::Renderer>()
        .unwrap()
        .low_latency();
    let (technology, reason) = match latency.availability() {
        Ok(technology) => (technology.name().to_owned(), std::string::String::new()),
        Err(why) => (std::string::String::new(), why.to_string()),
    };
    let report = Some(latency.report()).filter(|report| report.frame != 0);
    let figures = report.unwrap_or_default();
    let driver = figures.driver.unwrap_or_default();
    vec![
        ("has", Bool(true)),
        ("technology", String(technology)),
        ("reason", String(reason)),
        ("mode_before", U32(latency.mode().index())),
        ("set_on", Bool(true)),
        ("mode_on", U32(1)),
        ("set_boost", Bool(true)),
        ("mode_boost", U32(2)),
        ("reported", Bool(report.is_some())),
        ("frame", U64(figures.frame)),
        ("driver_frames", U32(driver.frames)),
        ("input_to_present_ms", F32(figures.input_to_present_ms)),
        ("driver_total_ms", F32(driver.total_ms)),
        ("driver_game_ms", F32(driver.game_ms)),
        ("driver_render_ms", F32(driver.render_ms)),
        ("simulation_ms", F32(driver.simulation_ms)),
        ("render_submit_ms", F32(driver.render_submit_ms)),
        ("present_ms", F32(driver.present_ms)),
        ("driver_ms", F32(driver.driver_ms)),
        ("os_render_queue_ms", F32(driver.os_render_queue_ms)),
        ("gpu_render_ms", F32(driver.gpu_render_ms)),
    ]
}

/// Holds the engine's own answers to what each world is there to show: a headless renderer has
/// no technology, a reason and no report; a driven one is NVIDIA Reflex, with no reason and a
/// report of frame 1 with the driver's two frames (10 ms from the simulation's start to the
/// GPU's end, on average).
pub fn check_low_latency_answers(want: &[(&'static str, PropertyValue)], driven: bool) {
    use PropertyValue::{Bool, F32, String, U32, U64};
    let answer = |name: &str| {
        want.iter()
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| panic!("no answer named {name}"))
    };
    assert_eq!(answer("mode_before"), U32(0), "off until it is asked for");
    if driven {
        assert_eq!(answer("technology"), String("NVIDIA Reflex".to_owned()));
        assert_eq!(answer("reason"), String(std::string::String::new()));
        assert_eq!(answer("reported"), Bool(true));
        assert_eq!(answer("frame"), U64(1));
        assert_eq!(answer("driver_frames"), U32(2));
        let PropertyValue::F32(total) = answer("driver_total_ms") else {
            panic!("driver_total_ms is not a float");
        };
        assert!((total - 10.0).abs() < 1e-3, "{total}");
    } else {
        assert_eq!(answer("technology"), String(std::string::String::new()));
        assert_eq!(
            answer("reason"),
            String("the renderer draws to no window".to_owned())
        );
        assert_eq!(answer("reported"), Bool(false));
        assert_eq!(answer("frame"), U64(0));
        assert_eq!(answer("driver_frames"), U32(0));
        assert_eq!(answer("driver_total_ms"), F32(0.0));
    }
}

/// `type_name`'s `pace` makes every ABI 1.51 low latency call, once of a renderer without a
/// window and once of one with a driver's mode; both probes must answer what the engine
/// answers, and leave the mode asked for at boost.
pub fn check_low_latency(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    if !low_latency_world(world) {
        return;
    }
    let me = world.spawn_bundle((Transform::default(),));
    host.add_script(world, me, type_name).unwrap();
    for driven in [false, true] {
        if driven {
            drive_low_latency(world);
        }
        let want = low_latency_answers(world);
        check_low_latency_answers(&want, driven);
        let names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
        let got = run(host, world, me, type_name, "pace", &names);
        assert_answers(type_name, &got, &want);
        assert_eq!(low_latency_mode(world), 2, "{type_name}: left at boost");
    }
}
