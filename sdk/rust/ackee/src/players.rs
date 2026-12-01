//! Local players and the pads' extras (ABI 1.41, Phase 60).
//!
//! Up to four people at one machine, each on their own device: the keyboard and mouse together,
//! or one pad. While a game lets them ([`Context::set_players_joining`]), a device nobody has
//! joins by pressing South or Start on a pad, or Enter on the keyboard. Each player reads their
//! own device through their own copy of the input map: their own contexts, and their own
//! bindings, kept in `bindings.<n>.ron`. A pad that goes leaves its player waiting
//! ([`PlayerInfo::lost`]) until it comes back. Players are numbered from 0.
//!
//! The single-player calls (`action_down`, `axis`, ...) still read every device together, so
//! a game that never lets players join reads input as it always did.
//!
//! A pad may have more than buttons and sticks: motion sensors, triggers that push back, and
//! fine haptics ([`Context::pad_capabilities`]). A pad without them answers that it has none,
//! and asking it for them changes nothing.
//!
//! On an engine older than 1.41 nobody joins, pads have no extras, and the game is not on a
//! Steam Deck.
//!
//! Since 1.53 a game can ask whether Steam Input reads a pad ([`Context::pad_steam_input`]):
//! such a pad hands the game the input map's actions, bound in Steam, and no buttons, and Steam
//! draws its prompts. On an older engine no pad is Steam's.

use ackee_script_api::*;

use crate::pad::{Pad, PadFamily};
use crate::{Context, Vec2, Vec3};

/// A local player's device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerInfo {
    /// Their pad, or `None` for the keyboard and mouse.
    pub pad: Option<Pad>,
    /// Their pad's family, while it is there.
    pub family: Option<PadFamily>,
    /// Their pad went and has not come back.
    pub lost: bool,
}

/// Something that happened to the local players this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerEvent {
    Joined(u32),
    Lost(u32),
    Returned(u32),
    /// A player was removed; those after them moved down one.
    Left(u32),
}

/// What a pad has beyond buttons, sticks and rumble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadCapabilities {
    pub motion: bool,
    pub adaptive_triggers: bool,
    pub hd_haptics: bool,
}

/// A pad's motion sensors, in the pad's frame: x right, y up, z towards the player.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PadMotion {
    /// Radians a second.
    pub gyro: Vec3,
    /// Metres a second squared, gravity included.
    pub accel: Vec3,
}

/// How an adaptive trigger pushes back. Positions and strengths run 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TriggerEffect {
    #[default]
    Off,
    /// Resists from `start` on.
    Feedback { start: f32, strength: f32 },
    /// Resists between `start` and `end`, then gives: a weapon's trigger.
    Weapon { start: f32, end: f32, strength: f32 },
    /// Buzzes from `start` on, `frequency` times a second.
    Vibration {
        start: f32,
        strength: f32,
        frequency: f32,
    },
}

impl Context<'_> {
    /// Whether the engine has local players and the pads' extras (ABI 1.41).
    pub fn has_local_players(&self) -> bool {
        self.api().abi_minor >= ACKEE_LOCAL_PLAYERS_MINOR
    }

    /// Lets devices nobody has join by pressing a join button, or stops them.
    pub fn set_players_joining(&mut self, on: bool) {
        if self.has_local_players() {
            // SAFETY: a plain call.
            unsafe { (self.api().players_set_joining)(self.raw.host, on) };
        }
    }

    /// How many local players have joined.
    pub fn player_count(&self) -> u32 {
        if !self.has_local_players() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().player_count)(self.raw.host) }
    }

    /// A local player's device; `None` for a player there isn't.
    pub fn player_info(&self, player: u32) -> Option<PlayerInfo> {
        if !self.has_local_players() {
            return None;
        }
        let mut out = AckeePlayerInfo::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().player_info)(self.raw.host, player, &mut out) };
        found.then(|| PlayerInfo {
            pad: (out.pad != 0).then(|| Pad::slot(out.pad - 1)),
            family: PadFamily::from_code(out.family),
            lost: out.lost,
        })
    }

    /// Removes a player; those after them move down one.
    pub fn remove_player(&mut self, player: u32) -> bool {
        // SAFETY: a plain call.
        self.has_local_players() && unsafe { (self.api().player_remove)(self.raw.host, player) }
    }

    /// What happened to the players this frame.
    pub fn player_events(&self) -> Vec<PlayerEvent> {
        if !self.has_local_players() {
            return Vec::new();
        }
        let mut events = [AckeePlayerEvent::default(); 16];
        // SAFETY: the buffer holds 16 events.
        let count = unsafe {
            (self.api().player_events)(self.raw.host, events.as_mut_ptr(), events.len() as u32)
        } as usize;
        events[..count.min(events.len())]
            .iter()
            .filter_map(|e| match e.kind {
                ACKEE_PLAYER_JOINED => Some(PlayerEvent::Joined(e.player)),
                ACKEE_PLAYER_LOST => Some(PlayerEvent::Lost(e.player)),
                ACKEE_PLAYER_RETURNED => Some(PlayerEvent::Returned(e.player)),
                ACKEE_PLAYER_LEFT => Some(PlayerEvent::Left(e.player)),
                _ => None,
            })
            .collect()
    }

    /// Is the action held on the player's device?
    pub fn player_action_down(&self, player: u32, action: &str) -> bool {
        // SAFETY: `action` is valid for its length.
        self.has_local_players()
            && unsafe {
                (self.api().player_action_down)(
                    self.raw.host,
                    player,
                    action.as_ptr().cast(),
                    action.len(),
                )
            }
    }

    /// Was it pressed on the player's device this frame?
    pub fn player_action_pressed(&self, player: u32, action: &str) -> bool {
        // SAFETY: `action` is valid for its length.
        self.has_local_players()
            && unsafe {
                (self.api().player_action_pressed)(
                    self.raw.host,
                    player,
                    action.as_ptr().cast(),
                    action.len(),
                )
            }
    }

    /// An axis on the player's device, -1 to 1.
    pub fn player_axis(&self, player: u32, axis: &str) -> f32 {
        if !self.has_local_players() {
            return 0.0;
        }
        // SAFETY: `axis` is valid for its length.
        unsafe { (self.api().player_axis)(self.raw.host, player, axis.as_ptr().cast(), axis.len()) }
    }

    /// A context's two-axis input on the player's device.
    pub fn player_vector(&self, player: u32, name: &str) -> Vec2 {
        if !self.has_local_players() {
            return Vec2::ZERO;
        }
        let mut out = AckeeVec2::default();
        // SAFETY: `name` is valid for its length and `out` writable.
        unsafe {
            (self.api().player_vector)(
                self.raw.host,
                player,
                name.as_ptr().cast(),
                name.len(),
                &mut out,
            )
        };
        Vec2::new(out.x, out.y)
    }

    /// Pushes one of the player's own input contexts.
    pub fn player_push_context(&mut self, player: u32, context: &str) -> bool {
        // SAFETY: `context` is valid for its length.
        self.has_local_players()
            && unsafe {
                (self.api().player_context_push)(
                    self.raw.host,
                    player,
                    context.as_ptr().cast(),
                    context.len(),
                )
            }
    }

    /// Pops one of the player's own input contexts.
    pub fn player_pop_context(&mut self, player: u32, context: &str) -> bool {
        // SAFETY: `context` is valid for its length.
        self.has_local_players()
            && unsafe {
                (self.api().player_context_pop)(
                    self.raw.host,
                    player,
                    context.as_ptr().cast(),
                    context.len(),
                )
            }
    }

    /// Rebinds one of the player's actions (`context` `""` for the map's own) to what their
    /// device pressed this frame, kept in their own bindings file. False if it pressed nothing.
    pub fn player_rebind(&mut self, player: u32, context: &str, action: &str) -> bool {
        // SAFETY: both strings are valid for their lengths.
        self.has_local_players()
            && unsafe {
                (self.api().player_rebind)(
                    self.raw.host,
                    player,
                    context.as_ptr().cast(),
                    context.len(),
                    action.as_ptr().cast(),
                    action.len(),
                )
            }
    }

    /// Rumbles the player's pad. False for a keyboard player or a lost pad.
    pub fn player_rumble(&mut self, player: u32, strong: f32, weak: f32, seconds: f32) -> bool {
        // SAFETY: plain values.
        self.has_local_players()
            && unsafe { (self.api().player_rumble)(self.raw.host, player, strong, weak, seconds) }
    }

    /// What a pad has beyond buttons, sticks and rumble.
    pub fn pad_capabilities(&self, pad: Pad) -> PadCapabilities {
        if !self.has_local_players() {
            return PadCapabilities::default();
        }
        // SAFETY: a plain call.
        let bits = unsafe { (self.api().pad_capabilities)(self.raw.host, pad.raw()) };
        PadCapabilities {
            motion: bits & ACKEE_PAD_CAP_MOTION != 0,
            adaptive_triggers: bits & ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS != 0,
            hd_haptics: bits & ACKEE_PAD_CAP_HD_HAPTICS != 0,
        }
    }

    /// A pad's motion sensors this frame; `None` for a pad without them.
    pub fn pad_motion(&self, pad: Pad) -> Option<PadMotion> {
        if !self.has_local_players() {
            return None;
        }
        let mut out = AckeePadMotion::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().pad_motion)(self.raw.host, pad.raw(), &mut out) };
        let v = |v: AckeeVec3| Vec3::new(v.x, v.y, v.z);
        found.then(|| PadMotion {
            gyro: v(out.gyro),
            accel: v(out.accel),
        })
    }

    /// Sets how a pad's left or right trigger pushes back. False, and nothing changed, for a
    /// pad without adaptive triggers.
    pub fn set_trigger_effect(&mut self, pad: Pad, right: bool, effect: TriggerEffect) -> bool {
        let raw = match effect {
            TriggerEffect::Off => AckeeTriggerEffect::default(),
            TriggerEffect::Feedback { start, strength } => AckeeTriggerEffect {
                kind: ACKEE_TRIGGER_FEEDBACK,
                start,
                strength,
                ..Default::default()
            },
            TriggerEffect::Weapon {
                start,
                end,
                strength,
            } => AckeeTriggerEffect {
                kind: ACKEE_TRIGGER_WEAPON,
                start,
                end,
                strength,
                ..Default::default()
            },
            TriggerEffect::Vibration {
                start,
                strength,
                frequency,
            } => AckeeTriggerEffect {
                kind: ACKEE_TRIGGER_VIBRATION,
                start,
                strength,
                frequency,
                ..Default::default()
            },
        };
        // SAFETY: `raw` is readable.
        self.has_local_players()
            && unsafe { (self.api().pad_trigger_effect)(self.raw.host, pad.raw(), right, &raw) }
    }

    /// A short haptic pulse on a pad's left or right side. False, and nothing done, for a pad
    /// without HD haptics.
    pub fn haptic_pulse(&mut self, pad: Pad, right: bool, strength: f32, seconds: f32) -> bool {
        // SAFETY: plain values.
        self.has_local_players()
            && unsafe {
                (self.api().pad_haptic)(self.raw.host, pad.raw(), right, strength, seconds)
            }
    }

    /// Whether the game runs on a Steam Deck.
    pub fn on_steam_deck(&self) -> bool {
        // SAFETY: a plain call.
        self.has_local_players() && unsafe { (self.api().steam_deck)(self.raw.host) }
    }

    /// Whether the engine says which pads Steam Input reads (ABI 1.53).
    pub fn has_pad_steam_input(&self) -> bool {
        self.api().abi_minor >= ACKEE_STEAM_INPUT_MINOR
    }

    /// Whether Steam Input reads the pad: its buttons and sticks reach the game only as the
    /// input map's actions, as the player bound them in Steam, so a game shows Steam's glyphs
    /// for it (rich text's `[icon=...]` does) and leaves its bindings to Steam. Known from the
    /// frame the pad connects, before anything on it is pressed; [`Pad::PLAYER`] asks about
    /// the player's pad. False for a pad the engine reads itself, for no such pad, without
    /// Steam Input (no Steam, `ackee run` without the Steam shim, Steam Input off for the
    /// game) and on an engine older than 1.53.
    pub fn pad_steam_input(&self, pad: Pad) -> bool {
        self.has_pad_steam_input() && host_call!(self, pad_steam_input, pad.raw())
    }
}
