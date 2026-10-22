//! Local players and the platform's controllers in the engine (Phase 60).
//!
//! **Local players** ([`ackee_platform::LocalPlayers`], a resource every game has) move on once
//! a frame after the input contexts: devices join while a game lets them, lost pads are found
//! again, and each player's own map moves its contexts. A player's bindings are kept in
//! `bindings.<n>.ron` beside player 0's `bindings.ron`, read when they join and written when
//! gameplay changes them (not while a replay plays, whose bindings are its own).
//!
//! **A platform's controller layer** (Steam Input, Phase 60b) turns each controller it has into
//! a pad slot, from the last slot down so gilrs's numbering is not disturbed. Each frame the
//! slot's actions are read by the input map's names, under the action set named by the topmost
//! active context (`Default` with none) of the local player playing on that pad, or of the
//! game's own map for a pad no player has; with the controller's motion. Rumble, trigger
//! effects and haptic pulses asked of the slot go back to the layer. While the layer has
//! controllers the runner does not read gilrs, which would see the same pads again. A replay
//! plays its recorded actions instead.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ackee_ecs::World;
use ackee_platform::{
    Input, InputMap, LocalPlayers, MAX_PADS, PadCapabilities, PadFamily, PadMotion, PlayerDevice,
    PlayerEvent, TriggerEffect, override_file_name,
};
use ackee_platform_services::{ControllerKind, Services, TriggerFeel};

use crate::game::{GameAssets, InputReplay};

/// The controllers a platform's layer has, by the pad slot each was given.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlatformControllers {
    /// Slot to controller handle.
    pub slots: BTreeMap<usize, u64>,
    /// The action set each controller was last given.
    sets: BTreeMap<u64, String>,
    /// Whether the game runs on a Steam Deck.
    pub on_deck: bool,
}

impl PlatformControllers {
    /// Whether a layer has controllers now: the runner leaves gilrs alone while it does.
    pub fn active(&self) -> bool {
        !self.slots.is_empty()
    }
}

fn family(kind: ControllerKind) -> PadFamily {
    match kind {
        ControllerKind::Xbox => PadFamily::Xbox,
        ControllerKind::PlayStation => PadFamily::PlayStation,
        ControllerKind::Switch => PadFamily::Nintendo,
        ControllerKind::SteamController | ControllerKind::SteamDeck => PadFamily::Steam,
        ControllerKind::Other => PadFamily::Generic,
    }
}

/// Every action and axis name the map knows, for asking a layer: (digital, analog).
fn action_names(map: &InputMap) -> (Vec<String>, Vec<String>) {
    let mut digital: Vec<String> = map.actions.keys().cloned().collect();
    let mut analog: Vec<String> = map.axes.keys().cloned().collect();
    for context in map.contexts.values() {
        digital.extend(context.actions.keys().cloned());
        analog.extend(context.axes.keys().cloned());
        analog.extend(context.vectors.keys().cloned());
    }
    digital.sort();
    digital.dedup();
    analog.sort();
    analog.dedup();
    (digital, analog)
}

/// The action set a map's contexts ask for: its topmost active context's name, `Default` with
/// none.
fn action_set(map: &InputMap) -> String {
    map.active_contexts()
        .first()
        .map_or_else(|| "Default".to_owned(), |c| (*c).to_owned())
}

/// First in the frame, after the platform's services: the layer's controllers into pad slots,
/// their actions read by the map's names. Nothing while a replay plays.
pub fn update_platform_controllers(world: &mut World) {
    if world.resource::<InputReplay>().is_some() {
        return;
    }
    let (digital_names, analog_names, set) = match world.resource::<InputMap>() {
        Some(map) => {
            let (digital, analog) = action_names(map);
            (digital, analog, action_set(map))
        }
        None => (Vec::new(), Vec::new(), "Default".to_owned()),
    };
    // A local player's pad follows that player's own contexts, not the game's.
    let player_sets: BTreeMap<usize, String> = world
        .resource::<LocalPlayers>()
        .map(|players| {
            players
                .players()
                .iter()
                .filter(|p| !p.lost)
                .filter_map(|p| match p.device {
                    PlayerDevice::Pad(slot) => Some((slot, action_set(&p.map))),
                    PlayerDevice::KeyboardMouse => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut known = world
        .remove_resource::<PlatformControllers>()
        .unwrap_or_default();
    let Some(services) = world.resource_mut::<Services>() else {
        world.insert_resource(known);
        return;
    };
    let Some(layer) = services.backend.controller_input() else {
        world.insert_resource(known);
        return;
    };
    layer.update();
    let controllers = layer.controllers();
    known.on_deck = layer.on_deck();
    // What each controller says this frame, read before the input is touched.
    struct Read {
        handle: u64,
        kind: ControllerKind,
        digital: BTreeMap<String, bool>,
        analog: BTreeMap<String, [f32; 2]>,
        glyphs: Vec<(String, String)>,
        motion: Option<([f32; 3], [f32; 3])>,
        capabilities: u32,
    }
    let mut reads = Vec::new();
    for controller in &controllers {
        let handle = controller.handle;
        let set = known
            .slots
            .iter()
            .find(|(_, h)| **h == handle)
            .and_then(|(slot, _)| player_sets.get(slot))
            .unwrap_or(&set);
        let set_changed = known.sets.get(&handle) != Some(set);
        if set_changed {
            layer.activate_action_set(handle, set);
            known.sets.insert(handle, set.clone());
        }
        let glyphs = if set_changed {
            digital_names
                .iter()
                .chain(&analog_names)
                .filter_map(|name| Some((name.clone(), layer.glyph(handle, name)?)))
                .collect()
        } else {
            Vec::new()
        };
        reads.push(Read {
            handle,
            kind: controller.kind,
            digital: digital_names
                .iter()
                .map(|name| (name.clone(), layer.digital(handle, name)))
                .collect(),
            analog: analog_names
                .iter()
                .map(|name| (name.clone(), layer.analog(handle, name)))
                .collect(),
            glyphs,
            motion: layer.motion(handle),
            capabilities: layer.capabilities(handle),
        });
    }
    let Some(input) = world.resource_mut::<Input>() else {
        world.insert_resource(known);
        return;
    };
    input.set_steam_deck(known.on_deck);
    // Controllers that went.
    let gone: Vec<usize> = known
        .slots
        .iter()
        .filter(|(_, handle)| !controllers.iter().any(|c| c.handle == **handle))
        .map(|(slot, _)| *slot)
        .collect();
    for slot in gone {
        input.disconnect_pad(slot);
        if let Some(handle) = known.slots.remove(&slot) {
            known.sets.remove(&handle);
        }
    }
    for read in reads {
        let slot = match known.slots.iter().find(|(_, h)| **h == read.handle) {
            Some((slot, _)) => *slot,
            None => {
                // From the last slot down, leaving gilrs's numbering alone.
                let Some(slot) = (0..MAX_PADS).rev().find(|s| {
                    !known.slots.contains_key(s) && !input.pad(*s).is_some_and(|p| p.connected())
                }) else {
                    continue;
                };
                input.connect_pad_identified(slot, family(read.kind), true, Some(read.handle));
                known.slots.insert(slot, read.handle);
                slot
            }
        };
        input.set_pad_capabilities(slot, PadCapabilities::from_bits(read.capabilities));
        input.set_pad_motion(
            slot,
            read.motion.map(|(gyro, accel)| PadMotion { gyro, accel }),
        );
        input.set_platform_actions(slot, read.digital, read.analog);
        for (action, path) in read.glyphs {
            input.set_platform_glyph(slot, &action, &path);
        }
        // A controller whose actions did something is the player's pad, as a pressed button
        // makes one.
        if input
            .platform_actions(slot)
            .is_some_and(|a| a.digital.values().any(|d| *d))
        {
            input.use_pad(slot);
        }
    }
    world.insert_resource(known);
}

/// Late in the frame: rumble, trigger effects and haptic pulses asked of a layer's pads go to
/// it, before the runner hands what is left to gilrs.
pub fn play_platform_controller_output(world: &mut World) {
    let Some(known) = world.resource::<PlatformControllers>().cloned() else {
        return;
    };
    if !known.active() {
        return;
    }
    let mut out = Vec::new();
    if let Some(input) = world.resource_mut::<Input>() {
        for (&slot, &handle) in &known.slots {
            out.push((
                handle,
                input.take_rumble(slot),
                input.take_trigger_effects(slot),
                input.take_haptics(slot),
            ));
        }
    }
    let Some(services) = world.resource_mut::<Services>() else {
        return;
    };
    let Some(layer) = services.backend.controller_input() else {
        return;
    };
    for (handle, rumble, triggers, haptics) in out {
        if let Some(rumble) = rumble {
            layer.rumble(handle, rumble.strong, rumble.weak);
        }
        for (right, effect) in [false, true].into_iter().zip(triggers) {
            if let Some(effect) = effect {
                layer.trigger_effect(handle, right, feel(effect));
            }
        }
        for pulse in haptics {
            layer.haptic_pulse(handle, pulse.right, pulse.strength, pulse.seconds);
        }
    }
}

fn feel(effect: TriggerEffect) -> TriggerFeel {
    match effect {
        TriggerEffect::Off => TriggerFeel::Off,
        TriggerEffect::Feedback { start, strength } => TriggerFeel::Feedback { start, strength },
        TriggerEffect::Weapon {
            start,
            end,
            strength,
        } => TriggerFeel::Weapon {
            start,
            end,
            strength,
        },
        TriggerEffect::Vibration {
            start,
            strength,
            frequency,
        } => TriggerFeel::Vibration {
            start,
            strength,
            frequency,
        },
    }
}

/// Where a local player's bindings are kept.
fn bindings_path(world: &World, player: usize) -> Option<PathBuf> {
    let assets = world.resource::<GameAssets>()?;
    Some(assets.save_dir.join(override_file_name(player as u32)))
}

/// After the input contexts: the local players move on a frame, a player who joined gets their
/// bindings, and bindings gameplay changed are written.
pub fn update_local_players(world: &mut World) {
    let seconds = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, ackee_core::Time::real_delta_secs);
    let replaying = world.resource::<InputReplay>().is_some();
    if world.resource::<LocalPlayers>().is_none() {
        world.insert_resource(LocalPlayers::default());
    }
    let mut players = world
        .remove_resource::<LocalPlayers>()
        .expect("inserted above");
    if let (Some(input), Some(map)) = (world.resource::<Input>(), world.resource::<InputMap>()) {
        players.update(input, map, seconds);
    } else if let Some(input) = world.resource::<Input>() {
        players.update(input, &InputMap::default(), seconds);
    }
    let joined: Vec<usize> = players
        .events()
        .iter()
        .filter_map(|e| match e {
            PlayerEvent::Joined(i) => Some(*i),
            _ => None,
        })
        .collect();
    for index in joined {
        ackee_core::log::info!(player = index, device = ?players.player(index).map(|p| p.device), "a local player joined");
        if replaying {
            continue;
        }
        let Some(path) = bindings_path(world, index) else {
            continue;
        };
        if let (Ok(overrides), Some(player)) = (
            ackee_platform::InputOverrides::load(&path),
            players.player_mut(index),
        ) {
            player.map.set_overrides(overrides);
            player.map.take_bindings_changed();
        }
    }
    for index in 0..players.count() {
        let changed = players
            .player_mut(index)
            .is_some_and(|p| p.map.take_bindings_changed());
        if changed
            && !replaying
            && let (Some(path), Some(player)) = (bindings_path(world, index), players.player(index))
            && let Err(error) = player.map.overrides().save(&path)
        {
            ackee_core::log::error!(%error, player = index, "cannot save a player's bindings");
        }
    }
    world.insert_resource(players);
}
