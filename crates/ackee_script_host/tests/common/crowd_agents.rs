//! The ABI 1.48 check both probes run (Phase 67): a walking crowd's agents reach the engine's
//! bridge on the ground (x and z, the y dropped), and its answers reach gameplay with y 0.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{CrowdAgentState, CrowdAgentsApi, ScriptHost};

/// A bridge that writes down what it is asked and answers for one crowd of thirty agents, four
/// of them arrived.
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

impl CrowdAgentsApi for Recorded {
    fn agent_count(&self, _: &World, entity: Entity) -> u32 {
        if entity == self.crowd { 30 } else { 0 }
    }
    fn arrived_count(&self, _: &World, entity: Entity) -> u32 {
        if entity == self.crowd { 4 } else { 0 }
    }
    fn add_agent(
        &self,
        _: &mut World,
        entity: Entity,
        position: [f32; 2],
        goal: [f32; 2],
    ) -> Option<u32> {
        self.note(format!(
            "add {} {} {} {}",
            position[0], position[1], goal[0], goal[1]
        ));
        (entity == self.crowd).then_some(30)
    }
    fn remove_agent(&self, _: &mut World, entity: Entity, agent: u32) -> bool {
        self.note(format!("remove {agent}"));
        entity == self.crowd && agent < 30
    }
    fn set_goal(&self, _: &mut World, entity: Entity, agent: u32, goal: [f32; 2]) -> bool {
        self.note(format!("goal {agent} {} {}", goal[0], goal[1]));
        entity == self.crowd && agent < 30
    }
    fn agent(&self, _: &World, entity: Entity, agent: u32) -> Option<CrowdAgentState> {
        (entity == self.crowd && agent < 30).then_some(CrowdAgentState {
            position: [1.0, 2.0],
            velocity: [0.5, -0.5],
            goal: [20.0, 10.0],
            arrived: agent == 3,
            band: 2,
        })
    }
}

/// `type_name`'s `play` makes every 1.48 call; both probes must report the same.
pub fn check_crowd_agents(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let crowd = world.spawn_bundle((Transform::default(),));
    let recorded = Recorded {
        calls: Arc::default(),
        crowd,
    };
    host.set_crowd_agents_api(Some(Box::new(recorded.clone())));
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
        ("agents", PropertyValue::I32(30)),
        ("arrived", PropertyValue::I32(4)),
        ("added", PropertyValue::I32(30)),
        ("refused", PropertyValue::Bool(true)),
        ("x", PropertyValue::F32(1.0)),
        ("height", PropertyValue::F32(0.0)),
        ("z", PropertyValue::F32(2.0)),
        ("pace", PropertyValue::F32(0.5)),
        ("goal_z", PropertyValue::F32(10.0)),
        ("there", PropertyValue::Bool(true)),
        ("band", PropertyValue::I32(2)),
        ("missing", PropertyValue::Bool(true)),
        ("sent", PropertyValue::Bool(true)),
        ("removed", PropertyValue::Bool(true)),
        ("stale", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        [
            "add 0 -5 20 10",
            "add 0 0 0 0",
            "goal 3 -20 10",
            "remove 3",
            "remove 30",
        ],
        "{type_name}"
    );
    host.set_crowd_agents_api(None);
}
