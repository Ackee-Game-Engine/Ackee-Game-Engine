//! What a running game is in a networked session.

use std::fmt;

/// A client's own id, as the server assigned it: a world resource while it is joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalClient(pub crate::PeerId);

/// The part a process plays. A world resource; [`NetRole::Standalone`] until a server or
/// client is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NetRole {
    /// No networking: one player, everything simulated locally.
    #[default]
    Standalone,
    /// A headless server that simulates the game for its clients.
    DedicatedServer,
    /// A server with a local player.
    ListenServer,
    /// Connected to a server; predicts its own player, shows the rest as the server says.
    Client,
}

impl NetRole {
    /// Whether this process runs the authoritative simulation for clients.
    pub fn is_server(self) -> bool {
        matches!(self, NetRole::DedicatedServer | NetRole::ListenServer)
    }

    /// Whether this process is connected to a server as a player (a listen server's local
    /// player counts).
    pub fn is_client(self) -> bool {
        matches!(self, NetRole::ListenServer | NetRole::Client)
    }

    /// Whether the simulation here is the truth: standalone games and servers.
    pub fn has_authority(self) -> bool {
        !matches!(self, NetRole::Client)
    }

    /// Whether a network session is involved at all.
    pub fn is_networked(self) -> bool {
        self != NetRole::Standalone
    }

    /// Whether someone plays on this machine (everything but a dedicated server).
    pub fn has_local_player(self) -> bool {
        self != NetRole::DedicatedServer
    }

    /// The name used in settings and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            NetRole::Standalone => "standalone",
            NetRole::DedicatedServer => "dedicated-server",
            NetRole::ListenServer => "listen-server",
            NetRole::Client => "client",
        }
    }

    /// The role with a given [`name`](Self::name).
    pub fn from_name(name: &str) -> Option<NetRole> {
        [
            NetRole::Standalone,
            NetRole::DedicatedServer,
            NetRole::ListenServer,
            NetRole::Client,
        ]
        .into_iter()
        .find(|role| role.name() == name)
    }
}

impl fmt::Display for NetRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_answer_the_questions_the_engine_asks() {
        assert!(NetRole::Standalone.has_authority());
        assert!(!NetRole::Standalone.is_server());
        assert!(!NetRole::Standalone.is_client());
        assert!(!NetRole::Standalone.is_networked());
        assert!(NetRole::DedicatedServer.is_server());
        assert!(!NetRole::DedicatedServer.is_client());
        assert!(!NetRole::DedicatedServer.has_local_player());
        assert!(NetRole::ListenServer.is_server());
        assert!(NetRole::ListenServer.is_client());
        assert!(NetRole::ListenServer.has_authority());
        assert!(!NetRole::Client.has_authority());
        assert!(NetRole::Client.is_client());
        assert!(NetRole::Client.has_local_player());
    }

    #[test]
    fn names_round_trip() {
        for role in [
            NetRole::Standalone,
            NetRole::DedicatedServer,
            NetRole::ListenServer,
            NetRole::Client,
        ] {
            assert_eq!(NetRole::from_name(role.name()), Some(role));
            assert_eq!(role.to_string(), role.name());
        }
        assert_eq!(NetRole::from_name("host"), None);
        assert_eq!(NetRole::default(), NetRole::Standalone);
    }
}
