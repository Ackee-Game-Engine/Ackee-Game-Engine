//! ABI 1.41 engine functions (Phase 60): local players and the pads' extras.
//!
//! A local player reads their own device through their own copy of the input map
//! ([`ackee_platform::LocalPlayers`]); the engine moves the players on before gameplay runs.
//! Reads go through [`with_host_parallel_safe`]; joining, removing, contexts, rebinding and
//! the pads' outputs change the frame's state and are refused in a parallel tick.

use std::ffi::{c_char, c_void};

use ackee_platform::{HapticPulse, Input, LocalPlayers, PlayerDevice, PlayerEvent, TriggerEffect};
use ackee_script_api::*;

use crate::api::{with_host, with_host_parallel_safe};
use crate::api_gameplay::text;

/// Reads a player through `f`.
fn read_player<T: Copy>(
    host: *mut c_void,
    player: u32,
    default: T,
    f: impl FnOnce(&ackee_platform::LocalPlayer) -> T,
) -> T {
    with_host_parallel_safe(host, default, |_, world| {
        world
            .resource::<LocalPlayers>()
            .and_then(|players| players.player(player as usize))
            .map_or(default, f)
    })
}

/// The local players, made where a game has none yet.
fn players(world: &mut ackee_ecs::World) -> &mut LocalPlayers {
    if world.resource::<LocalPlayers>().is_none() {
        world.insert_resource(LocalPlayers::default());
    }
    world
        .resource_mut::<LocalPlayers>()
        .expect("inserted above")
}

pub(crate) unsafe extern "C" fn players_set_joining(host: *mut c_void, on: bool) {
    with_host(host, (), |_, world| players(world).joining = on);
}

pub(crate) unsafe extern "C" fn player_count(host: *mut c_void) -> u32 {
    with_host_parallel_safe(host, 0, |_, world| {
        world
            .resource::<LocalPlayers>()
            .map_or(0, |p| p.count() as u32)
    })
}

pub(crate) unsafe extern "C" fn player_info(
    host: *mut c_void,
    player: u32,
    out: *mut AckeePlayerInfo,
) -> bool {
    let info = with_host_parallel_safe(host, None, |_, world| {
        let player = world
            .resource::<LocalPlayers>()?
            .player(player as usize)?
            .clone();
        let (pad, family) = match player.device {
            PlayerDevice::KeyboardMouse => (0, ACKEE_PAD_FAMILY_NONE),
            PlayerDevice::Pad(slot) => (
                slot as u32 + 1,
                world
                    .resource::<Input>()
                    .and_then(|input| input.pad(slot))
                    .filter(|p| p.connected())
                    .map_or(ACKEE_PAD_FAMILY_NONE, |p| p.family().code()),
            ),
        };
        Some(AckeePlayerInfo {
            pad,
            family,
            lost: player.lost,
        })
    });
    match (info, out.is_null()) {
        (Some(info), false) => {
            // SAFETY: the module passes a writable `AckeePlayerInfo`.
            unsafe { out.write(info) };
            true
        }
        (Some(_), true) => true,
        (None, _) => false,
    }
}

pub(crate) unsafe extern "C" fn player_remove(host: *mut c_void, player: u32) -> bool {
    with_host(host, false, |_, world| {
        players(world).remove(player as usize)
    })
}

pub(crate) unsafe extern "C" fn player_events(
    host: *mut c_void,
    out: *mut AckeePlayerEvent,
    capacity: u32,
) -> u32 {
    let events: Vec<AckeePlayerEvent> = with_host_parallel_safe(host, Vec::new(), |_, world| {
        world
            .resource::<LocalPlayers>()
            .map(|players| {
                players
                    .events()
                    .iter()
                    .map(|event| {
                        let (kind, player) = match *event {
                            PlayerEvent::Joined(p) => (ACKEE_PLAYER_JOINED, p),
                            PlayerEvent::Lost(p) => (ACKEE_PLAYER_LOST, p),
                            PlayerEvent::Returned(p) => (ACKEE_PLAYER_RETURNED, p),
                            PlayerEvent::Left(p) => (ACKEE_PLAYER_LEFT, p),
                        };
                        AckeePlayerEvent {
                            kind,
                            player: player as u32,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    });
    if !out.is_null() {
        for (i, event) in events.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module passes `capacity` writable events.
            unsafe { out.add(i).write(*event) };
        }
    }
    events.len() as u32
}

pub(crate) unsafe extern "C" fn player_action_down(
    host: *mut c_void,
    player: u32,
    action: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(action) = (unsafe { text(action, length) }) else {
        return false;
    };
    read_player(host, player, false, |p| p.action_down(action))
}

pub(crate) unsafe extern "C" fn player_action_pressed(
    host: *mut c_void,
    player: u32,
    action: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(action) = (unsafe { text(action, length) }) else {
        return false;
    };
    read_player(host, player, false, |p| p.action_pressed(action))
}

pub(crate) unsafe extern "C" fn player_axis(
    host: *mut c_void,
    player: u32,
    axis: *const c_char,
    length: usize,
) -> f32 {
    // SAFETY: the module passes a valid string.
    let Some(axis) = (unsafe { text(axis, length) }) else {
        return 0.0;
    };
    read_player(host, player, 0.0, |p| p.axis(axis))
}

pub(crate) unsafe extern "C" fn player_vector(
    host: *mut c_void,
    player: u32,
    name: *const c_char,
    length: usize,
    out: *mut AckeeVec2,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    let Some(v) = read_player(host, player, None, |p| Some(p.vector(name))) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable `AckeeVec2`.
        unsafe { out.write(AckeeVec2 { x: v.x, y: v.y }) };
    }
    true
}

/// Changes a player's own map through `f`.
fn with_player_map(
    host: *mut c_void,
    player: u32,
    f: impl FnOnce(&mut ackee_platform::InputMap, &Input, PlayerDevice) -> bool,
) -> bool {
    with_host(host, false, |_, world| {
        let input = world.resource::<Input>().cloned().unwrap_or_default();
        let Some(player) = world
            .resource_mut::<LocalPlayers>()
            .and_then(|players| players.player_mut(player as usize))
        else {
            return false;
        };
        let device = player.device;
        f(&mut player.map, &input, device)
    })
}

pub(crate) unsafe extern "C" fn player_context_push(
    host: *mut c_void,
    player: u32,
    context: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(context) = (unsafe { text(context, length) }) else {
        return false;
    };
    with_player_map(host, player, |map, _, _| map.push_context(context))
}

pub(crate) unsafe extern "C" fn player_context_pop(
    host: *mut c_void,
    player: u32,
    context: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(context) = (unsafe { text(context, length) }) else {
        return false;
    };
    with_player_map(host, player, |map, _, _| map.pop_context(context))
}

pub(crate) unsafe extern "C" fn player_rebind(
    host: *mut c_void,
    player: u32,
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(context), Some(action)) = (unsafe { text(context, context_length) }, unsafe {
        text(action, action_length)
    }) else {
        return false;
    };
    if action.is_empty() {
        return false;
    }
    let context = (!context.is_empty()).then_some(context);
    with_player_map(host, player, |map, input, device| {
        // What the player's own device pressed, not anyone's.
        let Some(binding) = ackee_platform::first_pressed_binding(&input.view(device)) else {
            return false;
        };
        map.rebind_action(context, action, vec![binding]);
        true
    })
}

pub(crate) unsafe extern "C" fn player_rumble(
    host: *mut c_void,
    player: u32,
    strong: f32,
    weak: f32,
    seconds: f32,
) -> bool {
    with_host(host, false, |_, world| {
        let Some(slot) = world
            .resource::<LocalPlayers>()
            .and_then(|players| players.pad_slot(player as usize))
        else {
            return false;
        };
        let Some(input) = world.resource_mut::<Input>() else {
            return false;
        };
        input.rumble(slot, strong, weak, seconds);
        true
    })
}

pub(crate) unsafe extern "C" fn pad_capabilities(host: *mut c_void, pad: u32) -> u32 {
    with_host_parallel_safe(host, 0, |_, world| {
        let Some(input) = world.resource::<Input>() else {
            return 0;
        };
        input
            .resolve_pad(pad)
            .and_then(|slot| input.pad(slot))
            .map_or(0, |p| p.capabilities().bits())
    })
}

pub(crate) unsafe extern "C" fn pad_motion(
    host: *mut c_void,
    pad: u32,
    out: *mut AckeePadMotion,
) -> bool {
    let motion = with_host_parallel_safe(host, None, |_, world| {
        let input = world.resource::<Input>()?;
        input.pad(input.resolve_pad(pad)?)?.motion()
    });
    let Some(motion) = motion else {
        return false;
    };
    if !out.is_null() {
        let v = |[x, y, z]: [f32; 3]| AckeeVec3 { x, y, z };
        // SAFETY: the module passes a writable `AckeePadMotion`.
        unsafe {
            out.write(AckeePadMotion {
                gyro: v(motion.gyro),
                accel: v(motion.accel),
            })
        };
    }
    true
}

pub(crate) unsafe extern "C" fn pad_trigger_effect(
    host: *mut c_void,
    pad: u32,
    right: bool,
    effect: *const AckeeTriggerEffect,
) -> bool {
    if effect.is_null() {
        return false;
    }
    // SAFETY: the module passes a readable `AckeeTriggerEffect`.
    let raw = unsafe { effect.read() };
    let effect = match raw.kind {
        ACKEE_TRIGGER_OFF => TriggerEffect::Off,
        ACKEE_TRIGGER_FEEDBACK => TriggerEffect::Feedback {
            start: raw.start,
            strength: raw.strength,
        },
        ACKEE_TRIGGER_WEAPON => TriggerEffect::Weapon {
            start: raw.start,
            end: raw.end,
            strength: raw.strength,
        },
        ACKEE_TRIGGER_VIBRATION => TriggerEffect::Vibration {
            start: raw.start,
            strength: raw.strength,
            frequency: raw.frequency,
        },
        _ => return false,
    };
    with_host(host, false, |_, world| {
        let Some(input) = world.resource_mut::<Input>() else {
            return false;
        };
        let Some(slot) = input.resolve_pad(pad) else {
            return false;
        };
        input.set_trigger_effect(slot, right, effect)
    })
}

pub(crate) unsafe extern "C" fn pad_haptic(
    host: *mut c_void,
    pad: u32,
    right: bool,
    strength: f32,
    seconds: f32,
) -> bool {
    with_host(host, false, |_, world| {
        let Some(input) = world.resource_mut::<Input>() else {
            return false;
        };
        let Some(slot) = input.resolve_pad(pad) else {
            return false;
        };
        input.haptic_pulse(
            slot,
            HapticPulse {
                right,
                strength,
                seconds,
            },
        )
    })
}

pub(crate) unsafe extern "C" fn steam_deck(host: *mut c_void) -> bool {
    with_host_parallel_safe(host, false, |_, world| {
        world.resource::<Input>().is_some_and(Input::steam_deck)
    })
}
