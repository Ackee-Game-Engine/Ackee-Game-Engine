//! The ABI 1.45 check both probes run (Phase 64): synths reach the engine's bridge, and its
//! answers reach gameplay.

use std::sync::{Arc, Mutex};

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{ScriptHost, SynthApi};

/// A bridge that writes down what it is asked and plays one engine synth, handle 4.
#[derive(Debug, Clone, Default)]
struct Recorded {
    calls: Arc<Mutex<Vec<String>>>,
}

impl Recorded {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl SynthApi for Recorded {
    fn play(&self, _: &mut World, path: &str, volume: f32, at: Option<[f32; 3]>) -> Option<u32> {
        match at {
            Some(at) => {
                self.note(format!("play {path} at {}", at[0]));
                Some(5)
            }
            None => {
                self.note(format!("play {path} {volume}"));
                (path == "engine.synth.ron").then_some(4)
            }
        }
    }
    fn set(&self, _: &mut World, synth: u32, parameter: &str, value: f32) -> bool {
        self.note(format!("set {synth} {parameter} {value}"));
        synth == 4 && parameter == "rpm"
    }
    fn get(&self, _: &World, synth: u32, _: &str) -> Option<f32> {
        (synth == 4).then_some(2500.0)
    }
    fn trigger(&self, _: &mut World, synth: u32, trigger: &str) -> bool {
        self.note(format!("trigger {synth} {trigger}"));
        synth == 4
    }
    fn set_position(&self, _: &mut World, synth: u32, position: [f32; 3]) -> bool {
        self.note(format!("move {synth} {}", position[2]));
        synth == 5
    }
    fn stop(&self, _: &mut World, synth: u32, seconds: f32) -> bool {
        self.note(format!("stop {synth} {seconds}"));
        synth == 4
    }
    fn playing(&self, _: &World, synth: u32) -> bool {
        synth == 4
    }
}

/// `type_name`'s `play` makes every 1.45 call; both probes must report the same.
pub fn check_synth(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let recorded = Recorded::default();
    host.set_synth_api(Some(Box::new(recorded.clone())));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("engine", PropertyValue::I32(4)),
        ("missing", PropertyValue::Bool(true)),
        ("horn", PropertyValue::I32(5)),
        ("moved", PropertyValue::Bool(true)),
        ("revved", PropertyValue::Bool(true)),
        ("unknown", PropertyValue::Bool(false)),
        ("rpm", PropertyValue::F32(2500.0)),
        ("fired", PropertyValue::Bool(true)),
        ("playing", PropertyValue::Bool(true)),
        ("stopped", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        [
            "play engine.synth.ron 0.8",
            "play nope.synth.ron 1",
            "play horn.synth.ron at 3",
            "move 5 9",
            "set 4 rpm 2500",
            "set 4 load 1",
            "trigger 4 backfire",
            "stop 4 0.5",
        ],
        "{type_name}"
    );
    host.set_synth_api(None);
}
