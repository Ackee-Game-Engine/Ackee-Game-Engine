//! ABI 1.23 from gameplay code (`Timekeeper` in the Rust probe, `CppTimekeeper` in the C++
//! one): the pause, the time scale, the real frame time and preloading.

use std::time::Duration;

use ackee_core::Time;
use ackee_ecs::World;
use ackee_net::NetRole;
use ackee_reflect::PropertyValue;
use ackee_scene::{AssetPreloads, PreloadState, Transform};
use ackee_script_host::ScriptHost;

/// Everything a run of the probe's 1.23 calls left in the world, to compare across languages.
#[derive(Debug, Clone, PartialEq)]
pub struct Timekeeping {
    pub properties: Vec<(String, PropertyValue)>,
    pub paused: bool,
    pub scale: f32,
    pub requests: Vec<String>,
}

/// Runs the probe's 1.23 functions in a fresh world and checks what they did; returns it all for
/// the caller to compare with the other language's run.
pub fn check_timekeeper(host: &mut ScriptHost, world: &mut World, type_name: &str) -> Timekeeping {
    let mut time = Time::default();
    time.update_with_delta(Duration::from_millis(20));
    world.insert_resource(time);
    // Two preloads the engine has already finished: one well, one badly.
    let mut preloads = AssetPreloads::default();
    preloads.request("done.ron");
    preloads.request("broken.ron");
    preloads.take_requests();
    preloads.set_state("done.ron", PreloadState::Ready);
    preloads.set_state("broken.ron", PreloadState::Failed);
    world.insert_resource(preloads);

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    for function in ["clock", "loading"] {
        host.call_function(world, entity, type_name, function, &[])
            .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"));
    }
    // In a network session both are refused.
    world.insert_resource(NetRole::Client);
    host.call_function(world, entity, type_name, "networked", &[])
        .unwrap_or_else(|error| panic!("{type_name}.networked: {error}"));

    let names = [
        "has",
        "paused_ok",
        "was_paused",
        "unpaused_ok",
        "half_ok",
        "negative_ok",
        "scale",
        "real_dt",
        "taken",
        "states",
        "progress",
        "refused",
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
    assert_eq!(get("has"), yes, "{type_name}");
    assert_eq!(get("paused_ok"), yes, "{type_name}");
    assert_eq!(get("was_paused"), yes, "{type_name}");
    assert_eq!(get("unpaused_ok"), yes, "{type_name}");
    assert_eq!(get("half_ok"), yes, "{type_name}");
    assert_eq!(get("negative_ok"), no, "{type_name}");
    assert_eq!(get("scale"), PropertyValue::F32(0.5), "{type_name}");
    assert_eq!(
        get("real_dt"),
        PropertyValue::F32(Duration::from_millis(20).as_secs_f32()),
        "{type_name}"
    );
    // The empty path is refused; the other two are asked for, and so are loading; the two the
    // test finished say how they ended; the one nobody asked for is none of it.
    assert_eq!(get("taken"), PropertyValue::U32(2), "{type_name}");
    assert_eq!(
        get("states"),
        PropertyValue::U32(2 | (3 << 4) | (1 << 8)),
        "{type_name}"
    );
    assert_eq!(get("progress"), PropertyValue::F32(0.5), "{type_name}");
    assert_eq!(get("refused"), yes, "{type_name}");

    let time = world.resource::<Time>().unwrap();
    let (paused, scale) = (time.paused(), time.scale());
    assert!(paused, "{type_name}: the clock was left paused");
    assert_eq!(scale, 0.5, "{type_name}");
    let requests = world
        .resource_mut::<AssetPreloads>()
        .unwrap()
        .take_requests();
    assert_eq!(
        requests,
        ["prefabs/boss.ron", "models/boss.glb"],
        "{type_name}"
    );
    Timekeeping {
        properties,
        paused,
        scale,
        requests,
    }
}
