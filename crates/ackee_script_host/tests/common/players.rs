//! The ABI 1.41 check both probes run (Phase 60): a keyboard player and a PlayStation pad
//! player, the pad with motion and adaptive triggers and no haptics. Every 1.41 call is made
//! and its answer checked, the per-player rebind, context pop and vector included. Since 1.53
//! a third pad, in slot 7, is one Steam Input reads, which nobody has pressed anything on.

use ackee_ecs::World;
use ackee_platform::{
    Input, InputMap, KeyCode, LocalPlayers, PadButton, PadCapabilities, PadFamily, PadMotion,
    PlayerDevice, TriggerEffect,
};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

const MAP: &str = r#"(
    actions: { "Jump": [Key(Space), PadButton(South)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]) },
    contexts: { "Menu": (
        actions: { "Accept": (bindings: [Key(Enter)]) },
        vectors: { "Look": (x: (negative: [Key(KeyA)], positive: [Key(KeyD)])) },
    ) },
)"#;

/// `type_name`'s `play` makes every 1.41 call; both probes must report the same.
pub fn check_players(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let map: InputMap = ron::from_str(MAP).unwrap();
    let mut input = Input::default();
    input.connect_pad(0, PadFamily::Xbox, true);
    input.connect_pad(1, PadFamily::PlayStation, true);
    // A pad Steam Input reads, as `update_platform_controllers` connects one: from the last
    // slot down, with the actions it answered (none held).
    input.connect_pad_identified(7, PadFamily::Xbox, true, Some(77));
    input.set_platform_actions(7, Default::default(), Default::default());
    input.set_pad_capabilities(
        1,
        PadCapabilities {
            motion: true,
            adaptive_triggers: true,
            hd_haptics: false,
        },
    );
    input.set_pad_motion(
        1,
        Some(PadMotion {
            gyro: [0.0, 1.5, 0.0],
            accel: [0.0, -9.8, 0.0],
        }),
    );
    let mut players = LocalPlayers::default();
    players.joining = true;
    // The keyboard and pad 1 join on the same frame: the keyboard first.
    input.set_key(KeyCode::Enter, true);
    input.set_pad_button(1, PadButton::South, true);
    players.update(&input, &map, 1.0 / 60.0);
    input.end_frame();
    // Then the keyboard player walks right and the pad player holds Jump.
    input.set_key(KeyCode::KeyD, true);
    players.update(&input, &map, 1.0 / 60.0);
    assert_eq!(players.player(1).unwrap().device, PlayerDevice::Pad(1));
    world.insert_resource(map);
    world.insert_resource(input);
    world.insert_resource(players);
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("count", PropertyValue::I32(2)),
        ("keyboard", PropertyValue::Bool(true)),
        ("second_pad", PropertyValue::I32(2)),
        ("second_family", PropertyValue::I32(2)),
        ("jumped", PropertyValue::Bool(true)),
        ("keyboard_jumped", PropertyValue::Bool(false)),
        ("moving", PropertyValue::F32(1.0)),
        ("rumbled", PropertyValue::Bool(true)),
        ("keyboard_rumbled", PropertyValue::Bool(false)),
        ("motion", PropertyValue::Bool(true)),
        ("gyro_y", PropertyValue::F32(1.5)),
        ("trigger_set", PropertyValue::Bool(true)),
        ("haptic", PropertyValue::Bool(false)),
        ("deck", PropertyValue::Bool(false)),
        ("steam_pad", PropertyValue::Bool(true)),
        ("player_pad_steam", PropertyValue::Bool(false)),
        ("empty_slot_steam", PropertyValue::Bool(false)),
        ("events", PropertyValue::I32(0)),
        ("rebound", PropertyValue::Bool(true)),
        ("pad_rebound", PropertyValue::Bool(false)),
        ("jumps_rebound", PropertyValue::Bool(true)),
        ("menu_pushed", PropertyValue::Bool(true)),
        ("look_x", PropertyValue::F32(1.0)),
        ("popped", PropertyValue::Bool(true)),
        ("popped_again", PropertyValue::Bool(false)),
        ("look_after", PropertyValue::F32(0.0)),
        ("pushed", PropertyValue::Bool(true)),
        ("removed", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    let input = world.resource_mut::<Input>().unwrap();
    assert_eq!(input.pending_rumble(1).map(|r| r.strong), Some(0.5));
    assert_eq!(
        input.take_trigger_effects(1),
        [
            None,
            Some(TriggerEffect::Feedback {
                start: 0.3,
                strength: 0.7
            })
        ]
    );
    let players = world.resource::<LocalPlayers>().unwrap();
    assert_eq!(players.count(), 1);
    // The rebinding is player 0's own, held for their bindings file: D, which their keyboard
    // pressed.
    assert_eq!(
        players
            .player(0)
            .unwrap()
            .map
            .overrides()
            .actions
            .get("Jump"),
        Some(&vec![ackee_platform::Binding::Key(KeyCode::KeyD)])
    );
}
