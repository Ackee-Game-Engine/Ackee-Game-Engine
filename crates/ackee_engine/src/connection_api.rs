//! The engine behind the ABI 1.42 calls (Phase 61): voice chat ([`crate::voice_chat`]) and the
//! connection's events ([`crate::netplay::ConnectionEvents`]), reached by gameplay through
//! `ackee_script_host`'s [`ConnectionApi`] as the sequence calls are through `ActionApi`.

use ackee_ecs::World;
use ackee_script_host::ffi::{
    ACKEE_CONNECTION_AWAY, ACKEE_CONNECTION_BECAME_HOST, ACKEE_CONNECTION_HOST_LEFT,
    ACKEE_CONNECTION_LOST, ACKEE_CONNECTION_REJOINED, ACKEE_NET_STATE_CONNECTING,
    ACKEE_NET_STATE_HOSTING, ACKEE_NET_STATE_JOINED, ACKEE_NET_STATE_OFFLINE,
    ACKEE_NET_STATE_RECONNECTING, ACKEE_NET_STATE_TRAVELLING, ACKEE_TALK_OFF,
    ACKEE_TALK_PUSH_TO_TALK, ACKEE_TALK_VOICE_ACTIVITY, AckeeReplayState,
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

    fn net_state(&self, world: &World) -> u32 {
        use crate::netplay::NetState;
        match crate::netplay::net_state(world) {
            NetState::Offline => ACKEE_NET_STATE_OFFLINE,
            NetState::Connecting => ACKEE_NET_STATE_CONNECTING,
            NetState::Travelling => ACKEE_NET_STATE_TRAVELLING,
            NetState::Joined => ACKEE_NET_STATE_JOINED,
            NetState::Reconnecting => ACKEE_NET_STATE_RECONNECTING,
            NetState::Hosting => ACKEE_NET_STATE_HOSTING,
        }
    }

    fn issue_token(&self, world: &World, subject: u64, seconds: u32) -> Option<String> {
        let lifetime = std::time::Duration::from_secs(u64::from(seconds));
        crate::netplay::issue_token(world, subject, lifetime).map(|token| token.to_text())
    }

    fn set_client_groups(&self, world: &mut World, client: u32, groups: u64) -> bool {
        joined_client(world, client).is_some_and(|(session, peer)| {
            session.set_client_groups(peer, groups);
            true
        })
    }

    fn set_spectator(&self, world: &mut World, client: u32, on: bool) -> bool {
        joined_client(world, client).is_some_and(|(session, peer)| {
            session.set_spectator(peer, on);
            true
        })
    }

    fn record_start(&self, world: &mut World, keyframe_ticks: u32, window_ticks: u32) -> bool {
        let settings = crate::netplay::RecordSettings {
            keyframe_interval: match keyframe_ticks {
                0 => ackee_net::replay::DEFAULT_KEYFRAME_INTERVAL,
                ticks => u64::from(ticks),
            },
            window: (window_ticks > 0).then_some(u64::from(window_ticks)),
        };
        let scene = world
            .resource::<crate::game::GameAssets>()
            .map(|assets| {
                let scene = assets
                    .scene
                    .strip_prefix(&assets.root)
                    .unwrap_or(&assets.scene);
                scene.to_string_lossy().replace('\\', "/")
            })
            .unwrap_or_default();
        match crate::netplay::start_recording(world, settings, &scene) {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, "gameplay could not start recording");
                false
            }
        }
    }

    fn record_save(&self, world: &mut World, path: &str) -> bool {
        let Some(file) = save_file(world, path) else {
            return false;
        };
        let Some(recording) = crate::netplay::recording_to_save(world) else {
            return false;
        };
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, recording.encode()));
        match written {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, file = %file.display(), "could not write a network recording");
                false
            }
        }
    }

    fn replay_start(&self, world: &mut World, path: &str) -> bool {
        let Some(file) = save_file(world, path) else {
            return false;
        };
        // Checked here, started at the end of the frame (`ReplayRequest`).
        let played = std::fs::read(&file)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                ackee_net::replay::NetRecording::decode(&bytes).map_err(|e| e.to_string())
            })
            .and_then(|recording| {
                if recording.header.protocol != ackee_net::PROTOCOL_VERSION {
                    return Err(format!(
                        "made with session protocol {}; this build speaks {}",
                        recording.header.protocol,
                        ackee_net::PROTOCOL_VERSION
                    ));
                }
                if recording.first_tick().is_none() {
                    return Err("the recording is empty".into());
                }
                if crate::netplay::request_replay(world, recording) {
                    Ok(())
                } else {
                    Err("a session is running".into())
                }
            });
        match played {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, file = %file.display(), "could not play a network recording");
                false
            }
        }
    }

    fn replay_seek(&self, world: &mut World, tick: u64) -> bool {
        crate::netplay::replay_seek(world, tick).is_ok()
    }

    fn replay_set_speed(&self, world: &mut World, speed: f32) {
        if let Some(replay) = world.resource_mut::<crate::netplay::NetReplay>() {
            replay.speed = f64::from(speed);
        }
    }

    fn replay_stop(&self, world: &mut World) {
        crate::netplay::request_stop_replay(world);
    }

    fn replay_state(&self, world: &World) -> Option<AckeeReplayState> {
        crate::netplay::replay_state(world).map(|state| AckeeReplayState {
            tick: state.tick,
            first: state.first,
            last: state.last,
            keyframes: u32::try_from(state.keyframes.len()).unwrap_or(u32::MAX),
            finished: state.finished,
        })
    }

    fn anti_cheat_violation(&self, world: &World) -> Option<String> {
        crate::netplay::anti_cheat(world)?
            .violations
            .last()
            .cloned()
    }

    fn client_steam_id(&self, world: &World, client: u32) -> Option<u64> {
        client_steam_id(world, client)
    }
}

/// The Steam id of joined client `client` (ABI 1.56, ADR 0155): its relay id, which over Steam's
/// relay is the Steam id Steam authenticated the connection as (SteamNetworkingMessages), never
/// anything the client sent. Only on a server hosting over the relay of the Steam backend: the
/// loopback, UDP and a stand-in store's relay have no Steam ids.
pub(crate) fn client_steam_id(world: &World, client: u32) -> Option<u64> {
    let steam = world
        .resource::<ackee_platform_services::Services>()
        .is_some_and(|services| services.backend.backend() == "steam");
    let relay = world.resource::<crate::platform_services::RelaySession>()?;
    // This machine hosts the relay session (a client's relay session is its host's).
    if !steam || relay.host() != ackee_net::Relay::self_id(&relay.relay) {
        return None;
    }
    let peer = ackee_net::PeerId(u64::from(client));
    let session = world.resource::<crate::netplay::ServerSession>()?;
    if !session.session.is_joined(peer) {
        return None;
    }
    session
        .session
        .transport()
        .peer_address(peer)
        .filter(|&id| id != 0)
}

/// The server's session and the peer `client` names, when it has joined.
fn joined_client(
    world: &mut World,
    client: u32,
) -> Option<(&mut crate::netplay::ServerSession, ackee_net::PeerId)> {
    let peer = ackee_net::PeerId(u64::from(client));
    let session = world.resource_mut::<crate::netplay::ServerSession>()?;
    session.session.is_joined(peer).then_some((session, peer))
}

/// `path` under the game's save directory: relative, and without `..` or a drive.
pub(crate) fn save_file(world: &World, path: &str) -> Option<std::path::PathBuf> {
    use std::path::{Component, Path};
    let relative = Path::new(path);
    let plain = !path.is_empty()
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !plain {
        ackee_core::log::warn!(
            path,
            "a file gameplay writes or reads must stay in the save directory"
        );
        return None;
    }
    let assets = world.resource::<crate::game::GameAssets>()?;
    Some(assets.save_dir.join(relative))
}
