//! Phase 60: local players through the engine's systems, and a platform's controller layer
//! (Steam Input) against a recording backend.

use std::sync::{Arc, Mutex};

use ackee_engine::ecs::World;
use ackee_engine::local_players::{
    PlatformControllers, play_platform_controller_output, update_local_players,
    update_platform_controllers,
};
use ackee_engine::platform::{
    Input, InputMap, LocalPlayers, PadButton, PadFamily, PlayerDevice, TriggerEffect,
};
use ackee_engine::platform_services::{PlatformServices, Services};
use ackee_platform_services::{
    Controller, ControllerInput, ControllerKind, RecordingControllers, TriggerFeel,
};

/// A recording controller layer the test can still read once the world owns it.
#[derive(Debug, Clone, Default)]
struct Shared(Arc<Mutex<RecordingControllers>>);

impl ControllerInput for Shared {
    fn controllers(&self) -> Vec<Controller> {
        self.0.lock().unwrap().controllers()
    }
    fn activate_action_set(&mut self, controller: u64, set: &str) -> bool {
        self.0.lock().unwrap().activate_action_set(controller, set)
    }
    fn digital(&self, controller: u64, action: &str) -> bool {
        self.0.lock().unwrap().digital(controller, action)
    }
    fn analog(&self, controller: u64, action: &str) -> [f32; 2] {
        self.0.lock().unwrap().analog(controller, action)
    }
    fn glyph(&self, controller: u64, action: &str) -> Option<String> {
        self.0.lock().unwrap().glyph(controller, action)
    }
    fn on_deck(&self) -> bool {
        self.0.lock().unwrap().on_deck()
    }
    fn motion(&self, controller: u64) -> Option<([f32; 3], [f32; 3])> {
        self.0.lock().unwrap().motion(controller)
    }
    fn capabilities(&self, controller: u64) -> u32 {
        self.0.lock().unwrap().capabilities(controller)
    }
    fn rumble(&mut self, controller: u64, strong: f32, weak: f32) {
        self.0.lock().unwrap().rumble(controller, strong, weak);
    }
    fn trigger_effect(&mut self, controller: u64, right: bool, feel: TriggerFeel) {
        self.0
            .lock()
            .unwrap()
            .trigger_effect(controller, right, feel);
    }
    fn haptic_pulse(&mut self, controller: u64, right: bool, strength: f32, seconds: f32) {
        self.0
            .lock()
            .unwrap()
            .haptic_pulse(controller, right, strength, seconds);
    }
}

/// A store with nothing but controllers.
#[derive(Debug)]
struct Steamish(Shared);

impl PlatformServices for Steamish {
    fn backend(&self) -> &str {
        "recording"
    }
    fn unlock_achievement(&mut self, _: &str) -> bool {
        false
    }
    fn achievement(&self, _: &str) -> Option<bool> {
        None
    }
    fn clear_achievement(&mut self, _: &str) -> bool {
        false
    }
    fn set_stat(&mut self, _: &str, _: f64) -> bool {
        false
    }
    fn stat(&self, _: &str) -> Option<f64> {
        None
    }
    fn store_stats(&mut self) -> bool {
        false
    }
    fn submit_score(&mut self, _: &str, _: i64) -> bool {
        false
    }
    fn set_presence(&mut self, _: &str, _: &str) -> bool {
        false
    }
    fn clear_presence(&mut self) {}
    fn cloud_write(&mut self, _: &str, _: &[u8]) -> bool {
        false
    }
    fn cloud_read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn cloud_files(&self) -> Vec<String> {
        Vec::new()
    }
    fn controller_input(&mut self) -> Option<&mut dyn ControllerInput> {
        Some(&mut self.0)
    }
}

const MAP: &str = r#"(
    actions: { "Jump": [Key(Space), PadButton(South)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]) },
    contexts: {
        "Menu": (actions: { "Accept": (bindings: [Key(Enter)]) }),
    },
)"#;

fn world(shared: &Shared) -> World {
    let mut world = World::new();
    world.insert_resource(Input::default());
    world.insert_resource(ron::from_str::<InputMap>(MAP).unwrap());
    world.insert_resource(Services::new(Box::new(Steamish(shared.clone()))));
    world
}

#[test]
fn steam_input_controllers_are_pads_whose_actions_are_the_maps() {
    let shared = Shared::default();
    {
        let mut layer = shared.0.lock().unwrap();
        layer.controllers.push(Controller {
            handle: 42,
            kind: ControllerKind::SteamDeck,
        });
        layer.digital.insert((42, "Jump".into()), true);
        layer.analog.insert((42, "MoveRight".into()), [0.5, 0.0]);
        layer
            .glyphs
            .insert("Jump".into(), "/steam/glyphs/deck_a.png".into());
        layer.capabilities.insert(42, 1 | 4);
        layer.motion.insert(42, ([0.0, 0.5, 0.0], [0.0, -9.8, 0.0]));
        layer.deck = true;
    }
    let mut world = world(&shared);
    update_platform_controllers(&mut world);
    let known = world.resource::<PlatformControllers>().unwrap().clone();
    assert!(known.active() && known.on_deck);
    assert_eq!(
        known.slots.get(&7),
        Some(&42),
        "the last slot, leaving gilrs's alone"
    );
    let input = world.resource::<Input>().unwrap();
    let pad = input.pad(7).unwrap();
    assert!(pad.connected());
    assert_eq!(pad.family(), PadFamily::Steam);
    assert_eq!(pad.identity(), Some(42));
    assert!(pad.capabilities().motion && pad.capabilities().hd_haptics);
    assert!(!pad.capabilities().adaptive_triggers);
    assert_eq!(pad.motion().unwrap().gyro[1], 0.5);
    let map = world.resource::<InputMap>().unwrap();
    assert!(map.action_down(input, "Jump") && map.action_pressed(input, "Jump"));
    assert_eq!(map.axis(input, "MoveRight"), 0.5);
    assert_eq!(
        input
            .active_platform_actions()
            .unwrap()
            .glyphs
            .get("Jump")
            .unwrap(),
        "/steam/glyphs/deck_a.png"
    );
    assert_eq!(
        shared.0.lock().unwrap().active_sets.get(&42).unwrap(),
        "Default"
    );
    // Rumble and haptics go to the layer; a trigger effect the pad cannot take goes nowhere.
    {
        let input = world.resource_mut::<Input>().unwrap();
        input.rumble(7, 1.0, 0.5, 0.2);
        assert!(input.haptic_pulse(
            7,
            ackee_engine::platform::HapticPulse {
                right: true,
                strength: 0.8,
                seconds: 0.05
            }
        ));
        assert!(!input.set_trigger_effect(
            7,
            true,
            TriggerEffect::Feedback {
                start: 0.1,
                strength: 1.0
            }
        ));
    }
    play_platform_controller_output(&mut world);
    assert_eq!(
        shared.0.lock().unwrap().calls,
        ["rumble 42 1 0.5", "haptic 42 right 0.8 0.05"]
    );
    // The controller goes: so does its pad.
    shared.0.lock().unwrap().controllers.clear();
    world.resource_mut::<Input>().unwrap().end_frame();
    update_platform_controllers(&mut world);
    assert!(
        !world
            .resource::<Input>()
            .unwrap()
            .pad(7)
            .unwrap()
            .connected()
    );
    assert!(!world.resource::<PlatformControllers>().unwrap().active());
}

#[test]
fn a_pushed_context_is_the_controllers_action_set() {
    let shared = Shared::default();
    shared.0.lock().unwrap().controllers.push(Controller {
        handle: 5,
        kind: ControllerKind::PlayStation,
    });
    let mut world = world(&shared);
    world
        .resource_mut::<InputMap>()
        .unwrap()
        .push_context("Menu");
    update_platform_controllers(&mut world);
    assert_eq!(
        shared.0.lock().unwrap().active_sets.get(&5).unwrap(),
        "Menu"
    );
    assert_eq!(
        world.resource::<Input>().unwrap().pad(7).unwrap().family(),
        PadFamily::PlayStation
    );
}

#[test]
fn local_players_join_through_the_engine() {
    let mut world = World::new();
    world.insert_resource(ron::from_str::<InputMap>(MAP).unwrap());
    let mut input = Input::default();
    input.connect_pad(0, PadFamily::Xbox, true);
    input.connect_pad(1, PadFamily::PlayStation, true);
    world.insert_resource(input);
    let mut players = LocalPlayers::default();
    players.joining = true;
    world.insert_resource(players);
    update_local_players(&mut world);
    world.resource_mut::<Input>().unwrap().end_frame();
    world
        .resource_mut::<Input>()
        .unwrap()
        .set_pad_button(1, PadButton::South, true);
    update_local_players(&mut world);
    let players = world.resource::<LocalPlayers>().unwrap();
    assert_eq!(players.count(), 1);
    assert_eq!(players.player(0).unwrap().device, PlayerDevice::Pad(1));
}
