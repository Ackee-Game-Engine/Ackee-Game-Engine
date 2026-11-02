//! The engine behind the ABI 1.42 calls (Phase 61): voice chat ([`crate::voice_chat`]) and the
//! connection's events ([`crate::netplay::ConnectionEvents`]), reached by gameplay through
//! `ackee_script_host`'s [`ConnectionApi`] as the sequence calls are through `ActionApi`.

use ackee_ecs::World;
use ackee_script_host::ffi::{
    ACKEE_CONNECTION_AWAY, ACKEE_CONNECTION_BECAME_HOST, ACKEE_CONNECTION_HOST_LEFT,
    ACKEE_CONNECTION_LOST, ACKEE_CONNECTION_REJOINED, ACKEE_TALK_OFF, ACKEE_TALK_PUSH_TO_TALK,
    ACKEE_TALK_VOICE_ACTIVITY,
};
use ackee_script_host::{ConnectionApi, ScriptHost};

use crate::netplay::{ClientSession, ConnectionEvents};
use crate::voice_chat::{TalkMode, VoiceChat};

/// Voice chat and the connection's events, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineConnection;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.connection_api().is_none() {
        host.set_connection_api(Some(Box::new(EngineConnection)));
    }
}

fn voice(world: &mut World) -> &mut VoiceChat {
    if world.resource::<VoiceChat>().is_none() {
        world.insert_resource(VoiceChat::default());
    }
    world.resource_mut::<VoiceChat>().expect("inserted above")
}

impl ConnectionApi for EngineConnection {
    fn voice_set_mode(&self, world: &mut World, mode: u32) -> bool {
        let mode = match mode {
            ACKEE_TALK_VOICE_ACTIVITY => TalkMode::VoiceActivity,
            ACKEE_TALK_PUSH_TO_TALK => TalkMode::PushToTalk,
            ACKEE_TALK_OFF => TalkMode::Off,
            _ => return false,
        };
        voice(world).settings.mode = mode;
        true
    }

    fn voice_set_push_to_talk(&self, world: &mut World, held: bool) {
        voice(world).push_to_talk = held;
    }

    fn voice_set_muted(&self, world: &mut World, muted: bool) {
        voice(world).muted = muted;
    }

    fn voice_mute_player(&self, world: &mut World, client: u32, muted: bool) {
        voice(world).mute_player(client, muted);
    }

    fn voice_set_volume(&self, world: &mut World, client: u32, volume: f32) {
        voice(world).set_player_volume(client, volume);
    }

    fn voice_set_range(&self, world: &mut World, metres: Option<f32>) {
        voice(world).range = metres;
    }

    fn voice_talking(&self, world: &World, client: u32) -> bool {
        world
            .resource::<VoiceChat>()
            .is_some_and(|voice| voice.talking(client))
    }

    fn voice_sending(&self, world: &World) -> bool {
        world
            .resource::<VoiceChat>()
            .is_some_and(VoiceChat::sending)
    }

    fn connection_events(&self, world: &World) -> Vec<(u32, u32, u32)> {
        let Some(events) = world.resource::<ConnectionEvents>() else {
            return Vec::new();
        };
        let mut out: Vec<(u32, u32, u32)> = events
            .away
            .iter()
            .map(|&client| (ACKEE_CONNECTION_AWAY, client, 0))
            .collect();
        out.extend(
            events
                .rejoined
                .iter()
                .map(|&(old, new)| (ACKEE_CONNECTION_REJOINED, old, new)),
        );
        if events.host_left {
            let successor = world
                .resource::<ClientSession>()
                .and_then(|session| session.migration.as_ref())
                .and_then(|migration| migration.successor)
                .map_or(0, |id| id as u32);
            out.push((ACKEE_CONNECTION_HOST_LEFT, successor, 0));
        } else if events.lost_now {
            out.push((ACKEE_CONNECTION_LOST, 0, 0));
        }
        if events.became_host {
            out.push((ACKEE_CONNECTION_BECAME_HOST, 0, 0));
        }
        out
    }

    fn reconnecting(&self, world: &World) -> bool {
        world
            .resource::<ClientSession>()
            .and_then(|session| session.reconnect.as_ref())
            .is_some_and(crate::netplay::Reconnect::trying)
    }

    fn set_host_migration(&self, world: &mut World, on: bool) -> bool {
        crate::platform_services::set_host_migration(world, on)
    }

    fn net_refusal(&self, world: &World) -> Option<String> {
        world
            .resource::<crate::netplay::NetRefusal>()
            .map(|refusal| refusal.0.clone())
    }
}
