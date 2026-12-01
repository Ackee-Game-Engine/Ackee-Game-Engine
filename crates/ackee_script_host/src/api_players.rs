//! ABI 1.41 engine functions (Phase 60): local players and the pads' extras.
//!
//! A local player reads their own device through their own copy of the input map
//! ([`ackee_platform::LocalPlayers`]); the engine moves the players on before gameplay runs.
//! Reads go through [`with_host_parallel_safe`]; joining, removing, contexts, rebinding and
//! the pads' outputs change the frame's state and are refused in a parallel tick.

use crate::api::HostState;
use ackee_abi_core::{OptOut, SliceOut};
use ackee_ecs::World;

use ackee_platform::{HapticPulse, Input, LocalPlayers, PlayerDevice, PlayerEvent, TriggerEffect};
use ackee_script_api::*;

/// Reads a player through `f`.
fn read_player<T: Copy>(
    world: &World,
    player: u32,
    default: T,
    f: impl FnOnce(&ackee_platform::LocalPlayer) -> T,
) -> T {
    world
        .resource::<LocalPlayers>()
        .and_then(|players| players.player(player as usize))
        .map_or(default, f)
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

pub(crate) fn players_set_joining(_: &mut HostState, world: &mut World, on: bool) {
    players(world).joining = on
}

pub(crate) fn player_count(_: &mut HostState, world: &mut World) -> u32 {
    world
        .resource::<LocalPlayers>()
        .map_or(0, |p| p.count() as u32)
}

pub(crate) fn player_info(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    out: OptOut<'_, AckeePlayerInfo>,
) -> bool {
    let info = (|| {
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
    })();
    match info {
        Some(info) => {
            out.set(info);
            true
        }
        None => false,
    }
}

pub(crate) fn player_remove(_: &mut HostState, world: &mut World, player: u32) -> bool {
    players(world).remove(player as usize)
}

pub(crate) fn player_events(
    _: &mut HostState,
    world: &mut World,
    out: SliceOut<'_, AckeePlayerEvent>,
) -> u32 {
    let events: Vec<AckeePlayerEvent> = {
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
    };
    out.fill(events.iter().copied());
    events.len() as u32
}

pub(crate) fn player_action_down(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    action: &str,
) -> bool {
    read_player(world, player, false, |p| p.action_down(action))
}

pub(crate) fn player_action_pressed(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    action: &str,
) -> bool {
    read_player(world, player, false, |p| p.action_pressed(action))
}

pub(crate) fn player_axis(_: &mut HostState, world: &mut World, player: u32, axis: &str) -> f32 {
    read_player(world, player, 0.0, |p| p.axis(axis))
}

pub(crate) fn player_vector(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    name: &str,
    out: OptOut<'_, AckeeVec2>,
) -> bool {
    let Some(v) = read_player(world, player, None, |p| Some(p.vector(name))) else {
        return false;
    };
    out.set(AckeeVec2 { x: v.x, y: v.y });
    true
}

/// Changes a player's own map through `f`.
fn with_player_map(
    world: &mut World,
    player: u32,
    f: impl FnOnce(&mut ackee_platform::InputMap, &Input, PlayerDevice) -> bool,
) -> bool {
    let input = world.resource::<Input>().cloned().unwrap_or_default();
    let Some(player) = world
        .resource_mut::<LocalPlayers>()
        .and_then(|players| players.player_mut(player as usize))
    else {
        return false;
    };
    let device = player.device;
    f(&mut player.map, &input, device)
}

pub(crate) fn player_context_push(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    context: &str,
) -> bool {
    with_player_map(world, player, |map, _, _| map.push_context(context))
}

pub(crate) fn player_context_pop(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    context: &str,
) -> bool {
    with_player_map(world, player, |map, _, _| map.pop_context(context))
}

pub(crate) fn player_rebind(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    context: &str,
    action: &str,
) -> bool {
    if action.is_empty() {
        return false;
    }
    let context = (!context.is_empty()).then_some(context);
    with_player_map(world, player, |map, input, device| {
        // What the player's own device pressed, not anyone's.
        let Some(binding) = ackee_platform::first_pressed_binding(&input.view(device)) else {
            return false;
        };
        map.rebind_action(context, action, vec![binding]);
        true
    })
}

pub(crate) fn player_rumble(
    _: &mut HostState,
    world: &mut World,
    player: u32,
    strong: f32,
    weak: f32,
    seconds: f32,
) -> bool {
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
}

pub(crate) fn pad_capabilities(_: &mut HostState, world: &mut World, pad: u32) -> u32 {
    let Some(input) = world.resource::<Input>() else {
        return 0;
    };
    input
        .resolve_pad(pad)
        .and_then(|slot| input.pad(slot))
        .map_or(0, |p| p.capabilities().bits())
}

pub(crate) fn pad_motion(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    out: OptOut<'_, AckeePadMotion>,
) -> bool {
    let motion = (|| {
        let input = world.resource::<Input>()?;
        input.pad(input.resolve_pad(pad)?)?.motion()
    })();
    let Some(motion) = motion else {
        return false;
    };
    let v = |[x, y, z]: [f32; 3]| AckeeVec3 { x, y, z };
    out.set(AckeePadMotion {
        gyro: v(motion.gyro),
        accel: v(motion.accel),
    });
    true
}

pub(crate) fn pad_trigger_effect(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    right: bool,
    raw: AckeeTriggerEffect,
) -> bool {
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
    let Some(input) = world.resource_mut::<Input>() else {
        return false;
    };
    let Some(slot) = input.resolve_pad(pad) else {
        return false;
    };
    input.set_trigger_effect(slot, right, effect)
}

pub(crate) fn pad_haptic(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    right: bool,
    strength: f32,
    seconds: f32,
) -> bool {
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
}

pub(crate) fn steam_deck(_: &mut HostState, world: &mut World) -> bool {
    world.resource::<Input>().is_some_and(Input::steam_deck)
}

/// ABI 1.53: whether Steam Input reads the pad, its actions coming from Steam rather than its
/// buttons.
pub(crate) fn pad_steam_input(_: &mut HostState, world: &mut World, pad: u32) -> bool {
    world.resource::<Input>().is_some_and(|input| {
        input
            .resolve_pad(pad)
            .is_some_and(|slot| input.pad_steam_input(slot))
    })
}
