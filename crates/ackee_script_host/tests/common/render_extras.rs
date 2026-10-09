//! The ABI 1.44 check both probes run (Phase 63): crowds and post effects reach the engine's
//! bridge, and its answers reach gameplay.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{CrowdMember, RenderExtrasApi, ScriptHost};

/// A bridge that writes down what it is asked and answers for one crowd of twelve.
#[derive(Debug, Clone)]
struct Recorded {
    calls: Arc<Mutex<Vec<String>>>,
    crowd: Entity,
}

impl Recorded {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl RenderExtrasApi for Recorded {
    fn member_count(&self, _: &World, entity: Entity) -> u32 {
        if entity == self.crowd { 12 } else { 0 }
    }
    fn member(&self, _: &World, entity: Entity, member: u32) -> Option<CrowdMember> {
        (entity == self.crowd && member < 12).then_some(CrowdMember {
            position: [1.0, 0.0, 2.0],
            yaw: 0.5,
            scale: 1.0,
            clip: 1,
            time: 0.25,
            speed: 1.5,
        })
    }
    fn set_member(&self, _: &mut World, entity: Entity, member: u32, value: CrowdMember) -> bool {
        self.note(format!("set {member} {} {}", value.clip, value.speed));
        entity == self.crowd
    }
    fn add_member(&self, _: &mut World, entity: Entity, value: CrowdMember) -> Option<u32> {
        self.note(format!("add {}", value.position[0]));
        (entity == self.crowd).then_some(12)
    }
    fn play(
        &self,
        _: &mut World,
        entity: Entity,
        member: u32,
        clip: &str,
        time: f32,
        speed: f32,
    ) -> bool {
        self.note(format!("play {member} {clip} {time} {speed}"));
        entity == self.crowd
    }
    fn post_set(&self, _: &mut World, effect: &str, parameter: &str, value: [f32; 4]) -> bool {
        self.note(format!("post {effect} {parameter} {}", value[0]));
        effect == "vignette"
    }
    fn post_get(&self, _: &World, effect: &str, _: &str) -> Option<[f32; 4]> {
        (effect == "vignette").then_some([0.4, 0.0, 0.0, 1.0])
    }
    fn post_enable(&self, _: &mut World, effect: &str, enabled: bool) -> bool {
        self.note(format!("enable {effect} {enabled}"));
        effect == "vignette"
    }
}

/// `type_name`'s `play` makes every 1.44 call; both probes must report the same.
pub fn check_render_extras(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let crowd = world.spawn_bundle((Transform::default(),));
    let recorded = Recorded {
        calls: Arc::default(),
        crowd,
    };
    host.set_render_extras_api(Some(Box::new(recorded.clone())));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "play",
        &[PropertyValue::Entity(crowd.to_bits())],
    )
    .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("members", PropertyValue::I32(12)),
        ("clip", PropertyValue::I32(1)),
        ("speed", PropertyValue::F32(1.5)),
        ("placed", PropertyValue::Bool(true)),
        ("added", PropertyValue::I32(12)),
        ("played", PropertyValue::Bool(true)),
        ("strength", PropertyValue::F32(0.4)),
        ("tuned", PropertyValue::Bool(true)),
        ("missing", PropertyValue::Bool(true)),
        ("disabled", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        [
            "set 3 2 0.5",
            "add 4",
            "play 5 wave 0.5 2",
            "post vignette strength 0.7",
            "enable vignette false",
        ],
        "{type_name}"
    );
    host.set_render_extras_api(None);
}
