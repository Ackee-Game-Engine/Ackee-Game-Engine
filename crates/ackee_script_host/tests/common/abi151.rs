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
