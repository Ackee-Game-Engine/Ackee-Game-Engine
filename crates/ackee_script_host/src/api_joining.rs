//! ABI 1.57: joining a server, hosting and leaving from gameplay
//! ([ADR 0158](../../../docs/adr/0158-joining-from-gameplay.md)).
//!
//! What a module asks for is a [`NetRequest`] in the world, which the engine makes at the end of
//! the frame, with no script running.

use ackee_abi_core::TextOut;
use ackee_ecs::World;
use ackee_net::{JoinToken, NetConfig, NetRequest, NetRole, split_address};
use ackee_script_api::*;

use crate::api::HostState;

/// Whether this machine is in a session, or will be.
fn in_session(world: &World) -> bool {
    world
        .resource::<NetRole>()
        .is_some_and(|role| *role != NetRole::Standalone)
        || matches!(
            world.resource::<NetRequest>(),
            Some(NetRequest::Connect { .. })
        )
}

pub(crate) fn net_connect(
    _: &mut HostState,
    world: &mut World,
    address: &str,
    token: Option<&str>,
) -> bool {
    let port = world
        .resource::<NetConfig>()
        .map_or(NetConfig::default().port, |config| config.port);
    let token = token.filter(|token| !token.is_empty());
    let serves = world
        .resource::<NetRole>()
        .is_some_and(|role| role.is_server());
    if serves
        || split_address(address, port).is_none()
        || token.is_some_and(|token| JoinToken::from_text(token).is_err())
    {
        return false;
    }
    world.insert_resource(NetRequest::Connect {
        address: address.to_owned(),
        token: token.map(str::to_owned),
    });
    true
}

pub(crate) fn net_disconnect(state: &mut HostState, world: &mut World) -> bool {
    // A name still being looked up is a connection too, which only the engine knows of.
    let connecting = net_state(state, world) != ACKEE_NET_STATE_OFFLINE;
    let leaves = in_session(world) || connecting;
    if leaves {
        world.insert_resource(NetRequest::Disconnect);
    }
    leaves
}

pub(crate) fn net_listen(_: &mut HostState, world: &mut World, port: u32, open: bool) -> bool {
    let Ok(port) = u16::try_from(port) else {
        return false;
    };
    if in_session(world) {
        return false;
    }
    let port = match port {
        0 => world
            .resource::<NetConfig>()
            .map_or(NetConfig::default().port, |config| config.port),
        port => port,
    };
    world.insert_resource(NetRequest::Listen { port, open });
    true
}

pub(crate) fn net_state(state: &mut HostState, world: &mut World) -> u32 {
    match world.resource::<NetRequest>() {
        Some(NetRequest::Connect { .. }) => return ACKEE_NET_STATE_CONNECTING,
        Some(NetRequest::Disconnect) => return ACKEE_NET_STATE_OFFLINE,
        _ => {}
    }
    crate::api_servers::connection(state)
        .map_or(ACKEE_NET_STATE_OFFLINE, |api| api.net_state(world))
}

pub(crate) fn net_token_issue(
    state: &mut HostState,
    world: &mut World,
    subject: u64,
    seconds: u32,
    out: TextOut<'_>,
) -> usize {
    crate::api_servers::connection(state)
        .and_then(|api| api.issue_token(world, subject, seconds))
        .map_or(0, |token| out.put(&token))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(world: &mut World, f: impl FnOnce(&mut HostState, &mut World) -> bool) -> bool {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        f(&mut state, world)
    }

    #[test]
    fn a_request_is_left_for_the_engine_and_nonsense_is_not() {
        let mut world = World::new();
        for bad in ["", "no such host/", "host:0"] {
            assert!(
                !with(&mut world, |s, w| net_connect(s, w, bad, None)),
                "{bad}"
            );
        }
        assert!(!with(&mut world, |s, w| net_connect(
            s,
            w,
            "host",
            Some("ackt1_x")
        )));
        assert!(!with(&mut world, net_disconnect), "nothing to leave");
        assert!(world.resource::<NetRequest>().is_none());
        assert!(with(&mut world, |s, w| net_connect(
            s,
            w,
            "10.0.0.2:9000",
            Some("")
        )));
        assert_eq!(
            world.resource::<NetRequest>(),
            Some(&NetRequest::Connect {
                address: "10.0.0.2:9000".into(),
                token: None,
            })
        );
        assert!(
            !with(&mut world, |s, w| net_listen(s, w, 0, true)),
            "one at a time"
        );
        assert!(with(&mut world, net_disconnect), "thought better of");
        assert_eq!(
            world.resource::<NetRequest>(),
            Some(&NetRequest::Disconnect)
        );
    }

    #[test]
    fn a_host_listens_on_the_projects_port_and_joins_nobody() {
        let mut world = World::new();
        assert!(!with(&mut world, |s, w| net_listen(s, w, 70_000, false)));
        assert!(with(&mut world, |s, w| net_listen(s, w, 0, false)));
        assert_eq!(
            world.resource::<NetRequest>(),
            Some(&NetRequest::Listen {
                port: 7777,
                open: false,
            })
        );
        world.insert_resource(NetRole::ListenServer);
        assert!(!with(&mut world, |s, w| net_connect(
            s, w, "10.0.0.2", None
        )));
        assert!(with(&mut world, net_disconnect), "it stops hosting");
    }
}
