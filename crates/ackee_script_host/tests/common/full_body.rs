//! The ABI 1.46 check both probes run (Phase 65): full-body IK reaches the engine's bridge, and
//! its answers reach gameplay.

use std::sync::{Arc, Mutex};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{FullBodyApi, ScriptHost};

/// A bridge that writes down what it is asked and answers for one humanoid, whose left hand was
/// solved to within 0.125 m.
#[derive(Debug, Clone)]
struct Recorded {
    calls: Arc<Mutex<Vec<String>>>,
    hero: Entity,
}

impl Recorded {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl FullBodyApi for Recorded {
    fn set_effector(
        &self,
        _: &mut World,
        entity: Entity,
        effector: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        self.note(format!(
            "set {effector} {} {} {weight}",
            position.y,
            rotation.is_some()
        ));
        entity == self.hero && effector != "tail"
    }
    fn pin_effector(&self, _: &mut World, entity: Entity, effector: &str, weight: f32) -> bool {
        self.note(format!("pin {effector} {weight}"));
        entity == self.hero
    }
    fn clear_effector(&self, _: &mut World, entity: Entity, effector: &str) -> bool {
        self.note(format!("clear {effector}"));
        entity == self.hero
    }
    fn set_joint(
        &self,
        _: &mut World,
        entity: Entity,
        joint: &str,
        stiffness: f32,
        max_degrees: f32,
    ) -> bool {
        self.note(format!("joint {joint} {stiffness} {max_degrees}"));
        entity == self.hero && joint == "spine"
    }
    fn set_body(&self, _: &mut World, entity: Entity, body_pull: f32, lean: f32) -> bool {
        self.note(format!("body {body_pull} {lean}"));
        entity == self.hero
    }
    fn effector_error(&self, _: &World, entity: Entity, effector: &str) -> Option<f32> {
        (entity == self.hero && effector == "left_hand").then_some(0.125)
    }
}

/// `type_name`'s `play` makes every 1.46 call; both probes must report the same.
pub fn check_full_body(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let hero = world.spawn_bundle((Transform::default(),));
    let recorded = Recorded {
        calls: Arc::default(),
        hero,
    };
    host.set_full_body_api(Some(Box::new(recorded.clone())));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "play",
        &[PropertyValue::Entity(hero.to_bits())],
    )
    .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("reached", PropertyValue::Bool(true)),
        ("turned", PropertyValue::Bool(true)),
        ("unknown", PropertyValue::Bool(false)),
        ("elsewhere", PropertyValue::Bool(false)),
        ("pinned", PropertyValue::Bool(true)),
        ("cleared", PropertyValue::Bool(true)),
        ("stiffened", PropertyValue::Bool(true)),
        ("no_joint", PropertyValue::Bool(false)),
        ("leaning", PropertyValue::Bool(true)),
        ("error", PropertyValue::F32(0.125)),
        ("unsolved", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        [
            "set left_hand 1.5 false 1",
            "set head 1.75 true 0.5",
            "set tail 0 false 1",
            "set left_hand 1.5 false 1",
            "pin left_foot 1",
            "clear head",
            "joint spine 0.5 30",
            "joint tail 0.5 30",
            "body 0.25 0.75",
        ],
        "{type_name}"
    );
    host.set_full_body_api(None);
}
