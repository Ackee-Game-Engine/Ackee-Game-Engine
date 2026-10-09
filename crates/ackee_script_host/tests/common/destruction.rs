//! The ABI 1.43 check both probes run (Phase 62): blows and soft bodies reach the engine's
//! bridge, and its answers reach gameplay.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{DestructionApi, ScriptHost};

/// A bridge that writes down what it is asked and answers for one wall and one jelly.
#[derive(Debug, Clone)]
struct Recorded {
    calls: Arc<Mutex<Vec<String>>>,
    wall: Entity,
    jelly: Entity,
}

impl Recorded {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl DestructionApi for Recorded {
    fn damage(
        &self,
        _: &mut World,
        entity: Option<Entity>,
        point: [f32; 3],
        radius: f32,
        amount: f32,
    ) -> u32 {
        match entity {
            None => {
                self.note(format!("area {} {radius} {amount}", point[1]));
                3
            }
            Some(e) => {
                self.note(format!("hit {amount}"));
                if e == self.wall { 2 } else { 0 }
            }
        }
    }
    fn shatter(&self, _: &mut World, entity: Entity) -> u32 {
        if entity == self.wall { 40 } else { 0 }
    }
    fn state(&self, _: &World, entity: Entity) -> Option<[u32; 4]> {
        (entity == self.wall).then_some([16, 5, 40, 12])
    }
    fn hash(&self, _: &World, entity: Entity) -> u64 {
        if entity == self.wall {
            0x1234_5678_9abc_def0
        } else {
            0
        }
    }
    fn soft_impulse(
        &self,
        _: &mut World,
        entity: Entity,
        _: [f32; 3],
        radius: f32,
        impulse: [f32; 3],
    ) -> bool {
        self.note(format!("push {radius} {}", impulse[1]));
        entity == self.jelly
    }
    fn soft_volume(&self, _: &World, entity: Entity) -> Option<f32> {
        (entity == self.jelly).then_some(0.97)
    }
    fn soft_set_compliance(&self, _: &mut World, entity: Entity, edge: f32, _: f32) -> bool {
        self.note(format!("soft {edge}"));
        entity == self.jelly
    }
}

/// `type_name`'s `play` makes every 1.43 call; both probes must report the same.
pub fn check_destruction(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let wall = world.spawn_bundle((Transform::default(),));
    let jelly = world.spawn_bundle((Transform::default(),));
    let recorded = Recorded {
        calls: Arc::default(),
        wall,
        jelly,
    };
    host.set_destruction_api(Some(Box::new(recorded.clone())));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "play",
        &[
            PropertyValue::Entity(wall.to_bits()),
            PropertyValue::Entity(jelly.to_bits()),
        ],
    )
    .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("area", PropertyValue::I32(3)),
        ("hit", PropertyValue::I32(2)),
        ("shattered", PropertyValue::I32(40)),
        ("pieces_off", PropertyValue::I32(5)),
        ("hash_low", PropertyValue::I32(0x9abc_def0_u32 as i32)),
        ("pushed", PropertyValue::Bool(true)),
        ("volume", PropertyValue::F32(0.97)),
        ("softened", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        ["area 2 1.5 400", "hit 50", "push 0.5 9", "soft 0.01"],
        "{type_name}"
    );
    host.set_destruction_api(None);
}
