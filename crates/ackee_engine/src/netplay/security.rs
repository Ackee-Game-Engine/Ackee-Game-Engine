//! Who a networked server lets in, and what a client brings (Phase 69c, ADR 0096's amendment).
//!
//! A server reachable from a network -- [`host_udp`](super::host_udp) for `ackee_server` and the
//! player's `--listen`, [`host_over_relay`](crate::platform_services::host_over_relay) for a
//! store's lobby -- admits only clients that bring a connect token (`ackee_net::auth`): one a
//! backend signed with a key the server holds (`--token-key`), or one this host signed after the
//! store vouched for the client's auth ticket. [`NetSecurity`], a world resource, says which;
//! without one, a networked server takes tokens. [`NetSecurity::Insecure`] (`--insecure`) admits
//! anyone, for development on a LAN, and says so in the log every time a server starts.
//!
//! A client says hello with [`NetCredential`], a world resource, when there is one (`--token`);
//! otherwise, over a network, with the store's auth ticket where the platform services have
//! one; otherwise with nothing, which only an insecure server admits.
//!
//! In-process sessions ([`start_server`](super::start_server) over the loopback, play in the
//! editor, every test that is not about this) are open: nothing outside the process reaches
//! them.

use std::time::Duration;

use ackee_ecs::World;
use ackee_net::{Admission, Credential, JoinToken, TicketCheck, TicketState, TokenGate, TokenKey};
use ackee_platform_services::{AuthState, AuthTickets, Services};

/// Who a networked server lets in: see the module's documentation. A world resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetSecurity {
    /// Anyone who can reach the server (`--insecure`): for development on a LAN.
    Insecure,
    /// Only clients with a connect token: signed by a backend holding one of `keys`, or by this
    /// host for an auth ticket its store vouches for.
    Tokens {
        keys: Vec<TokenKey>,
        /// What this server is called in tokens a backend signs for it alone; random without.
        audience: Option<u64>,
    },
}

impl Default for NetSecurity {
    fn default() -> Self {
        Self::Tokens {
            keys: Vec::new(),
            audience: None,
        }
    }
}

/// What this machine says hello with: a world resource (`--token`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetCredential(pub Credential);

/// The store's ticket check, as the session asks for it.
#[derive(Debug)]
struct StoreTickets(Box<dyn AuthTickets>);

impl TicketCheck for StoreTickets {
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        self.0.begin(user, ticket)
    }
    fn poll(&mut self, user: u64) -> TicketState {
        match self.0.poll(user) {
            AuthState::Pending => TicketState::Pending,
            AuthState::Valid => TicketState::Valid,
            AuthState::Invalid(why) => TicketState::Invalid(why),
        }
    }
    fn end(&mut self, user: u64) {
        self.0.end(user);
    }
}

/// The admission for a server this machine opens to a network, `what` naming it in the log:
/// open and said to be under `--insecure`, tokens otherwise, with the store's ticket check where
/// the platform services have one.
pub(crate) fn network_admission(world: &World, what: &str) -> Admission {
    let security = world.resource::<NetSecurity>().cloned().unwrap_or_default();
    match security {
        NetSecurity::Insecure => {
            ackee_core::log::warn!(
                server = what,
                "insecure: anyone who can reach this server may join (--insecure is for development on a LAN; leave it off to take only players with a connect token)"
            );
            Admission::Open
        }
        NetSecurity::Tokens { keys, audience } => {
            let mut gate = TokenGate::new().with_audience(audience.unwrap_or(0));
            for key in keys {
                gate = gate.with_backend_key(key);
            }
            let checker = world
                .resource::<Services>()
                .and_then(|services| services.backend.ticket_checker());
            if let Some(checker) = checker {
                gate = gate.with_tickets(Box::new(StoreTickets(checker)));
            }
            ackee_core::log::info!(
                server = what,
                audience = format_args!("{:016x}", gate.audience()),
                tickets = gate.checks_tickets(),
                "connect tokens required"
            );
            Admission::Tokens(gate)
        }
    }
}

/// The admission for a server over a store's relay (Phase 44c): tokens where the store checks
/// tickets (Steam), as for any networked server; open where it cannot, since its relay reaches
/// only the players in this player's lobby and those already talked to, whom the store has
/// already told apart. `--insecure` opens it either way.
pub(crate) fn relay_admission(world: &World) -> Admission {
    let checks = world
        .resource::<Services>()
        .is_some_and(|services| services.backend.ticket_checker().is_some());
    match world.resource::<NetSecurity>() {
        Some(NetSecurity::Insecure) => network_admission(world, "the store's relay"),
        _ if checks => network_admission(world, "the store's relay"),
        _ => {
            ackee_core::log::info!(
                "the store checks no tickets: its relay reaches only this lobby's players"
            );
            Admission::Open
        }
    }
}

/// What a client of a networked server says hello with: [`NetCredential`] where there is one,
/// else the store's auth ticket where it has one, else nothing.
pub(crate) fn network_credential(world: &mut World) -> Credential {
    if let Some(NetCredential(credential)) = world.resource::<NetCredential>()
        && *credential != Credential::None
    {
        return credential.clone();
    }
    let ticket = world
        .resource_mut::<Services>()
        .and_then(|services| services.backend.auth_ticket());
    match ticket {
        Some((user, ticket)) => Credential::Ticket { user, ticket },
        None => Credential::None,
    }
}

/// Signs a connect token for `subject` to join the server this machine runs, good for
/// `lifetime`: what a host hands a player over another channel (a chat message, a QR code). `None`
/// without a server, or for one that takes no tokens.
pub fn issue_token(world: &World, subject: u64, lifetime: Duration) -> Option<JoinToken> {
    let session = world.resource::<super::ServerSession>()?;
    Some(session.session.token_gate()?.issue(subject, lifetime))
}

/// The audience of the server this machine runs: what a backend's tokens for it name. `None`
/// without a server, or for one that takes no tokens.
pub fn server_audience(world: &World) -> Option<u64> {
    let session = world.resource::<super::ServerSession>()?;
    Some(session.session.token_gate()?.audience())
}
