//! Joining a server, hosting and leaving from gameplay (ADR 0158): what `--connect` and
//! `--listen` do, from a menu.
//!
//! Gameplay leaves a [`NetRequest`]; [`apply_net_request`] makes it at the end of the frame, with
//! the script host in the world and before any scene asked for in the same frame is loaded, so a
//! game can leave a server and load its menu in one go. An address that is a name is looked up
//! on a thread of its own, the game running on.
//!
//! The server's scene is the server's word ([`super::travel`]): a client joins from whatever
//! scene it is in and is taken to the server's. When the session is over, whoever ended it, the
//! machine is on its own again (`NetRole::Standalone`) in the world as it is, and gameplay takes
//! it from there: [`net_state`] says so, and [`NetRefusal`] why where there is a reason.
//!
//! Who may join is what it is on the command line (see the `security` module): a server takes
//! connect tokens, unless the game asks for an open one in so many words.

use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ackee_core::log;
use ackee_ecs::World;
use ackee_net::session::{ClientState, LeaveReason};
use ackee_net::transport::DisconnectReason;
use ackee_net::{Credential, JoinToken, NetConfig, NetRequest, NetRole, split_address};

use super::{
    ClientSession, NetCredential, NetRefusal, NetSecurity, Reconnect, ServerSession, host_udp,
    join_udp, stop,
};

/// Where this machine stands with a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetState {
    /// On its own.
    Offline,
    /// Looking the server up, reaching it, or waiting for its welcome.
    Connecting,
    /// In, and loading the scene the server is in.
    Travelling,
    /// In the game.
    Joined,
    /// Cut off, and trying to get back.
    Reconnecting,
    /// Serving others.
    Hosting,
}

/// Where this machine stands with a server.
pub fn net_state(world: &World) -> NetState {
    if world.resource::<ServerSession>().is_some() {
        return NetState::Hosting;
    }
    if let Some(session) = world.resource::<ClientSession>() {
        if session.reconnect.as_ref().is_some_and(Reconnect::trying) {
            return NetState::Reconnecting;
        }
        return match session.session.state() {
            ClientState::Ended(_) => NetState::Offline,
            ClientState::Joined { .. } if !session.arrived() => NetState::Travelling,
            ClientState::Joined { .. } => NetState::Joined,
            _ => NetState::Connecting,
        };
    }
    let asked = matches!(
        world.resource::<NetRequest>(),
        Some(NetRequest::Connect { .. })
    );
    match asked || world.resource::<Lookup>().is_some() {
        true => NetState::Connecting,
        false => NetState::Offline,
    }
}

/// A server's name being looked up.
struct Lookup {
    address: String,
    found: std::sync::Mutex<Receiver<Result<SocketAddr, String>>>,
}

/// The credential the game was started with (`--token`), while gameplay's own stands in for it.
struct LaunchCredential(Option<NetCredential>);

/// Makes the connection gameplay asked for, and goes on with one whose server was being looked
/// up (the engine's `process_requests`, before it loads any scene).
pub fn apply_net_request(world: &mut World) {
    match world.remove_resource::<NetRequest>() {
        Some(NetRequest::Disconnect) => leave(world),
        Some(NetRequest::Connect { address, token }) => {
            leave(world);
            if let Err(why) = connect(world, &address, token.as_deref()) {
                fail(world, why);
            }
        }
        Some(NetRequest::Listen { port, open }) => {
            leave(world);
            if let Err(why) = listen(world, port, open) {
                fail(world, why);
            }
        }
        None => {}
    }
    let found = world.resource::<Lookup>().and_then(|lookup| {
        let found = lookup.found.lock().unwrap_or_else(|e| e.into_inner());
        match found.try_recv() {
            Ok(found) => Some(found),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the lookup did not finish".into())),
        }
    });
    if let Some(found) = found {
        let name = world
            .remove_resource::<Lookup>()
            .map_or_else(String::new, |lookup| lookup.address);
        let joined = found
            .map_err(|error| format!("cannot find `{name}`: {error}"))
            .and_then(|address| join(world, address));
        if let Err(why) = joined {
            fail(world, why);
        }
    }
}

/// Puts a resource in the world, or takes it out.
fn set<R: Send + Sync + 'static>(world: &mut World, resource: Option<R>) {
    world.remove_resource::<R>();
    if let Some(resource) = resource {
        world.insert_resource(resource);
    }
}

/// On its own again, with nothing of an earlier connection left.
fn leave(world: &mut World) {
    world.remove_resource::<Lookup>();
    world.remove_resource::<NetRefusal>();
    if world.resource::<ServerSession>().is_some() || world.resource::<ClientSession>().is_some() {
        stop(world);
    }
}

fn fail(world: &mut World, why: String) {
    log::warn!(%why, "gameplay's connection did not start");
    world.insert_resource(NetRefusal(why));
}

fn connect(world: &mut World, address: &str, token: Option<&str>) -> Result<(), String> {
    // The credential the game was started with stays the one for every connection without a token
    // of its own, whatever gameplay joins with in between.
    if world.resource::<LaunchCredential>().is_none() {
        let launch = world.resource::<NetCredential>().cloned();
        world.insert_resource(LaunchCredential(launch));
    }
    let credential = match token {
        Some(token) => JoinToken::from_text(token)
            .map(|token| Some(NetCredential(Credential::Token(token))))
            .map_err(|error| format!("not a connect token: {error}"))?,
        None => world
            .resource::<LaunchCredential>()
            .and_then(|launch| launch.0.clone()),
    };
    set(world, credential);
    let default = world
        .resource::<NetConfig>()
        .map_or(NetConfig::default().port, |config| config.port);
    let (host, port) =
        split_address(address, default).ok_or_else(|| format!("`{address}` is not an address"))?;
    if let Ok(ip) = host.parse() {
        return join(world, SocketAddr::new(ip, port));
    }
    let (send, found) = channel();
    let name = host.clone();
    std::thread::Builder::new()
        .name("ackee net lookup".into())
        .spawn(move || {
            let answer = match (name.as_str(), port).to_socket_addrs() {
                // A server listens on IPv4 unless it was told otherwise.
                Ok(all) => {
                    let all: Vec<SocketAddr> = all.collect();
                    all.iter()
                        .find(|address| address.is_ipv4())
                        .or(all.first())
                        .copied()
                        .ok_or_else(|| "it has no address".to_owned())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = send.send(answer);
        })
        .map_err(|error| format!("cannot look `{host}` up: {error}"))?;
    world.insert_resource(Lookup {
        address: host,
        found: std::sync::Mutex::new(found),
    });
    Ok(())
}

fn join(world: &mut World, address: SocketAddr) -> Result<(), String> {
    let id = join_udp(world, address)?;
    log::info!(%address, id, "joining a server");
    if let Some(session) = world.resource_mut::<ClientSession>() {
        // Whatever gameplay has been doing in this scene, it is not the server's state.
        session.joined_by_gameplay();
    }
    Ok(())
}

fn listen(world: &mut World, port: u16, open: bool) -> Result<(), String> {
    let security = world.resource::<NetSecurity>().cloned();
    if open {
        world.insert_resource(NetSecurity::Insecure);
    }
    let bound = host_udp(world, ([0, 0, 0, 0], port).into(), NetRole::ListenServer);
    if open {
        // For this server only: the next one asks again.
        set(world, security);
    }
    let address = bound?;
    log::info!(%address, "hosting");
    Ok(())
}

/// A client session gameplay started is over: the machine is on its own again, told why where
/// it did not leave by itself. Called once a frame, after the client has read its transport.
pub(super) fn settle(world: &mut World) {
    let Some(session) = world.resource::<ClientSession>() else {
        return;
    };
    let ClientState::Ended(reason) = session.session.state() else {
        return;
    };
    if !session.started_by_gameplay() || session.reconnect.as_ref().is_some_and(Reconnect::trying) {
        return;
    }
    let was_in = session.session.rejoin_ticket().is_some();
    let why = match reason {
        LeaveReason::Refused(refusal) => refusal.to_string(),
        LeaveReason::Disconnected(DisconnectReason::TimedOut) if was_in => {
            "the connection was lost".into()
        }
        LeaveReason::Disconnected(DisconnectReason::TimedOut) => "no server answered".into(),
        LeaveReason::Disconnected(DisconnectReason::Remote) => "the server ended the game".into(),
        LeaveReason::Disconnected(reason) => reason.to_string(),
    };
    stop(world);
    if world.resource::<NetRefusal>().is_none() {
        world.insert_resource(NetRefusal(why));
    }
}
