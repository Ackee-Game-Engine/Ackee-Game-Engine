//! ABI 1.53 from gameplay code (`Chronicler` in the Rust probe, `CppChronicler` in the C++
//! one): a navigation link's ends and the wall clock (ADR 0153).

use ackee_core::math::Vec3;
use ackee_core::{ClockReading, WallClock};
use ackee_ecs::World;
use ackee_nav::{AgentType, LinkDesc, LinkKind, NavInput, NavWorld, QueryFilter};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// What the probes read of the clock: 2024-02-29 12:34:56 UTC, five and a half hours ahead of
/// it where the player is (so the local hour and minute both differ from UTC's).
const NOW: ClockReading = ClockReading {
    unix_seconds: 1_709_210_096,
    utc_offset_seconds: 19_800,
    simulated: false,
};

/// Runs the probe's 1.53 functions against a real navigation and a set clock and checks what
/// they read; returns every property for the caller to compare with the other language's run.
pub fn check_chronicler(
    host: &mut ScriptHost,
    world: &mut World,
    type_name: &str,
) -> Vec<(String, PropertyValue)> {
    // A yard and a deck over it, reached by a ladder whose link is an entity's, and a second
    // link whose far end is in the air, 40 m up: known to the navigation, joined to nothing.
    let ladder = world.spawn_bundle(Transform::default());
    let loose = world.spawn_bundle(Transform::default());
    let mut input = NavInput::default();
    input.add_box(Vec3::new(-15.0, -0.5, -15.0), Vec3::new(15.0, 0.0, 15.0));
    input.add_box(Vec3::new(5.0, 2.7, 5.0), Vec3::new(11.0, 3.0, 11.0));
    let (start, end) = (Vec3::new(4.3, 0.0, 8.0), Vec3::new(5.7, 3.0, 8.0));
    let mut link = LinkDesc::new(start, end, LinkKind::Ladder, true);
    link.id = ladder.to_bits();
    link.cost = 2.0;
    input.links.push(link);
    let mut nowhere = LinkDesc::new(
        Vec3::new(-8.0, 0.0, -8.0),
        Vec3::new(-8.0, 40.0, -8.0),
        LinkKind::Jump,
        false,
    );
    nowhere.id = loose.to_bits();
    input.links.push(nowhere);
    let settings = ackee_nav::BakeSettings {
        bounds_min: Vec3::new(-15.0, -1.0, -15.0),
        bounds_max: Vec3::new(15.0, 8.0, 15.0),
        tile_size: 32,
        ..Default::default()
    };
    let data = ackee_nav::bake(&input, &settings, &[AgentType::human("human")]);
    let names = vec![String::new(); ackee_nav::MAX_AREAS];
    world.insert_resource(NavWorld::new(data, vec![QueryFilter::default()], names));
    let mut clock = WallClock::default();
    clock.set(NOW);
    world.insert_resource(clock);

    // The probe sits on the loose link's entity, so its own entity is one with a link no path
    // goes through.
    let entity = loose;
    host.add_script(world, entity, type_name).unwrap();
    // Up the ladder onto the deck: the probe takes the link's entity from its path.
    let args: Vec<PropertyValue> = [-5.0, 0.0, 8.0, 8.0, 3.0, 8.0]
        .iter()
        .map(|&v| PropertyValue::F32(v))
        .collect();
    host.call_function(world, entity, type_name, "survey", &args)
        .unwrap_or_else(|error| panic!("{type_name}.survey: {error}"));
    host.call_function(world, entity, type_name, "tell_time", &[])
        .unwrap_or_else(|error| panic!("{type_name}.tell_time: {error}"));

    let names = [
        "has",
        "found",
        "start_x",
        "start_y",
        "start_z",
        "end_x",
        "end_y",
        "end_z",
        "span_y",
        "kind",
        "bidirectional",
        "enabled",
        "joined",
        "radius",
        "cost",
        "off",
        "on_again",
        "nobody",
        "loose_found",
        "loose_joined",
        "loose_end_y",
        "clock_found",
        "simulated",
        "offset",
        "stamp_high",
        "stamp_low",
        "year",
        "month",
        "day",
        "hour",
        "minute",
        "second",
        "weekday",
        "local_hour",
        "local_minute",
        "since",
        "iso",
    ];
    let properties: Vec<(String, PropertyValue)> = names
        .iter()
        .map(|name| {
            let value = host
                .get_property(world, entity, type_name, name)
                .unwrap_or_else(|| panic!("{type_name}.{name} missing"));
            ((*name).to_owned(), value)
        })
        .collect();
    let get = |name: &str| {
        properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    let yes = PropertyValue::Bool(true);
    let no = PropertyValue::Bool(false);
    let float = PropertyValue::F32;
    let int = PropertyValue::I32;
    assert_eq!(get("has"), yes, "{type_name}");
    // The link's own ends, as the navigation was built with them: not the points a path
    // through it lands on, which are on the floor nearby.
    assert_eq!(get("found"), yes, "{type_name}");
    assert_eq!(
        (get("start_x"), get("start_y"), get("start_z")),
        (float(start.x), float(start.y), float(start.z)),
        "{type_name}"
    );
    assert_eq!(
        (get("end_x"), get("end_y"), get("end_z")),
        (float(end.x), float(end.y), float(end.z)),
        "{type_name}"
    );
    assert_eq!(get("span_y"), float(3.0), "{type_name}: the ladder's rise");
    assert_eq!(get("kind"), int(LinkKind::Ladder as i32), "{type_name}");
    assert_eq!(get("bidirectional"), yes, "{type_name}");
    assert_eq!(get("enabled"), yes, "{type_name}");
    assert_eq!(get("joined"), yes, "{type_name}");
    assert_eq!(get("radius"), float(0.8), "{type_name}: a link's default");
    assert_eq!(get("cost"), float(2.0), "{type_name}");
    // Switched off from the module, the link says so, and says so again once it is back on.
    assert_eq!(get("off"), yes, "{type_name}");
    assert_eq!(get("on_again"), yes, "{type_name}");
    let nav = world.resource::<NavWorld>().unwrap();
    assert!(nav.link(ladder.to_bits()).unwrap().0.enabled, "{type_name}");
    // The null entity has no link.
    assert_eq!(get("nobody"), no, "{type_name}");
    // A link with an end in the air is known, with its ends, and joined to nothing.
    assert_eq!(get("loose_found"), yes, "{type_name}");
    assert_eq!(get("loose_joined"), no, "{type_name}");
    assert_eq!(get("loose_end_y"), float(40.0), "{type_name}");

    assert_eq!(get("clock_found"), yes, "{type_name}");
    assert_eq!(get("simulated"), no, "{type_name}");
    assert_eq!(get("offset"), int(19_800), "{type_name}");
    let stamp = NOW.unix_seconds;
    assert_eq!(get("stamp_high"), int((stamp >> 32) as i32), "{type_name}");
    assert_eq!(
        get("stamp_low"),
        PropertyValue::U32(stamp as u32),
        "{type_name}"
    );
    for (name, value) in [
        ("year", 2024),
        ("month", 2),
        ("day", 29),
        ("hour", 12),
        ("minute", 34),
        ("second", 56),
        ("weekday", 3),
        ("local_hour", 18),
        ("local_minute", 4),
        ("since", 180),
    ] {
        assert_eq!(get(name), int(value), "{type_name}.{name}");
    }
    // The local date and time as text, by the hash both probes take of it.
    let hash = "2024-02-29 18:04:56".bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    assert_eq!(get("iso"), PropertyValue::U32(hash), "{type_name}");
    assert!(
        world.resource::<WallClock>().unwrap().was_read(),
        "{type_name}: the engine knows the game read the clock"
    );
    world.remove_resource::<NavWorld>();
    world.remove_resource::<WallClock>();
    properties
}
