//! The ABI 1.42 check both probes run (Phase 61): voice chat's controls reach the engine's
//! bridge, and the bridge's answers and events reach gameplay.

use std::sync::{Arc, Mutex};

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ffi::{
    ACKEE_CONNECTION_BECAME_HOST, ACKEE_CONNECTION_HOST_LEFT, ACKEE_CONNECTION_REJOINED,
};
use ackee_script_host::{ConnectionApi, ScriptHost};

/// A bridge that writes down what it is asked and answers as a client that rejoined and is
/// going to a new host.
#[derive(Debug, Default, Clone)]
struct Recorded(Arc<Mutex<Vec<String>>>);

impl Recorded {
    fn note(&self, call: String) {
        self.0.lock().unwrap().push(call);
    }
}

impl ConnectionApi for Recorded {
    fn voice_set_mode(&self, _: &mut World, mode: u32) -> bool {
        self.note(format!("mode {mode}"));
        mode <= 2
    }
    fn voice_set_push_to_talk(&self, _: &mut World, held: bool) {
        self.note(format!("ptt {held}"));
    }
    fn voice_set_muted(&self, _: &mut World, muted: bool) {
        self.note(format!("muted {muted}"));
    }
    fn voice_mute_player(&self, _: &mut World, client: u32, muted: bool) {
        self.note(format!("mute {client} {muted}"));
    }
    fn voice_set_volume(&self, _: &mut World, client: u32, volume: f32) {
        self.note(format!("volume {client} {volume}"));
    }
    fn voice_set_range(&self, _: &mut World, metres: Option<f32>) {
        self.note(format!("range {metres:?}"));
    }
    fn voice_talking(&self, _: &World, client: u32) -> bool {
        client == 2
    }
    fn voice_sending(&self, _: &World) -> bool {
        true
    }
    fn connection_events(&self, _: &World) -> Vec<(u32, u32, u32)> {
        vec![
            (ACKEE_CONNECTION_REJOINED, 2, 5),
            (ACKEE_CONNECTION_HOST_LEFT, 1, 0),
            (ACKEE_CONNECTION_BECAME_HOST, 0, 0),
        ]
    }
    fn reconnecting(&self, _: &World) -> bool {
        true
    }
}

/// `type_name`'s `play` makes every 1.42 call; both probes must report the same.
pub fn check_connection(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let recorded = Recorded::default();
    host.set_connection_api(Some(Box::new(recorded.clone())));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("talking", PropertyValue::Bool(true)),
        ("quiet", PropertyValue::Bool(true)),
        ("sending", PropertyValue::Bool(true)),
        ("reconnecting", PropertyValue::Bool(true)),
        ("events", PropertyValue::I32(3)),
        ("rejoined_old", PropertyValue::I32(2)),
        ("rejoined_new", PropertyValue::I32(5)),
        ("successor", PropertyValue::I32(1)),
        ("became_host", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.0.lock().unwrap(),
        [
            "mode 1",
            "ptt true",
            "muted false",
            "mute 3 true",
            "volume 2 1.5",
            "range Some(20.0)",
            "range None",
        ],
        "{type_name}"
    );
    host.set_connection_api(None);
}
