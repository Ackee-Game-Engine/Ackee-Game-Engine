//! Connect tokens at the handshake (Phase 69c), over the loopback: a server that takes tokens
//! refuses a client without one, a forged, altered, expired, misdirected or spent one, and a
//! store ticket it cannot vouch for; it admits a backend's token and a checked ticket's, and a
//! client back for its own seat.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ackee_net::auth::{ISSUED_LIFETIME, unix_seconds};
use ackee_net::{
    Admission, Channel, ClientState, Credential, LeaveReason, LoopbackHub, NetClient, NetConfig,
    NetServer, NetworkConditions, PeerId, Refusal, SessionEvent, TICKET_TIMEOUT, TicketCheck,
    TicketState, TokenError, TokenGate, TokenKey,
};

const TICK: Duration = Duration::from_millis(16);
const SCHEMA: u64 = 0x5EED_1234_ABCD_0001;

fn step(server: &mut NetServer, clients: &mut [NetClient]) {
    server.flush();
    for client in clients.iter_mut() {
        client.flush();
    }
    server.update(TICK);
    for client in clients.iter_mut() {
        client.update(TICK);
    }
}

fn steps(server: &mut NetServer, clients: &mut [NetClient], count: usize) {
    for _ in 0..count {
        step(server, clients);
    }
}

fn refusals(server: &mut NetServer) -> Vec<Refusal> {
    std::iter::from_fn(|| server.poll_event())
        .filter_map(|event| match event {
            SessionEvent::Refused { refusal, .. } => Some(refusal),
            _ => None,
        })
        .collect()
}

fn refused(client: &NetClient) -> Option<&Refusal> {
    match client.state() {
        ClientState::Ended(LeaveReason::Refused(refusal)) => Some(refusal),
        _ => None,
    }
}

/// A backend's key, shared with the server.
fn backend() -> TokenKey {
    TokenKey::from_bytes([0x42; 32])
}

const AUDIENCE: u64 = 0xACEE_0069;

fn secure_server(hub: &LoopbackHub, gate: TokenGate) -> NetServer {
    NetServer::new(
        hub.server().expect("no server yet"),
        NetConfig {
            rejoin_grace: Duration::from_secs(3),
            voice_chat: false,
            ..Default::default()
        },
        SCHEMA,
    )
    .with_admission(Admission::Tokens(gate))
}

fn gate() -> TokenGate {
    TokenGate::new()
        .with_backend_key(backend())
        .with_audience(AUDIENCE)
}

fn token(subject: u64) -> Credential {
    Credential::Token(backend().issue(AUDIENCE, subject, unix_seconds(), ISSUED_LIFETIME))
}

#[test]
fn an_unauthenticated_client_is_refused_at_the_handshake() {
    let hub = LoopbackHub::new();
    let mut server = secure_server(&hub, gate());
    assert!(server.admission().is_secure());
    let mut clients = vec![NetClient::new(hub.client(), SCHEMA)];
    steps(&mut server, &mut clients, 4);
    assert_eq!(refused(&clients[0]), Some(&Refusal::Unauthenticated));
    assert!(server.clients().is_empty(), "never part of the game");
    assert_eq!(refusals(&mut server), [Refusal::Unauthenticated]);
    // The refusal says what to do.
    assert!(
        Refusal::Unauthenticated
            .to_string()
            .contains("connect token")
    );
}

#[test]
fn a_backends_token_admits_once() {
    let hub = LoopbackHub::new();
    let mut server = secure_server(&hub, gate());
    let credential = token(76_561_198_000_000_001);
    let mut clients =
        vec![NetClient::new(hub.client(), SCHEMA).with_credential(credential.clone())];
    steps(&mut server, &mut clients, 3);
    assert!(clients[0].is_joined(), "{:?}", clients[0].state());
    assert_eq!(server.clients(), [PeerId(1)]);
    // The same token again: spent.
    let mut again = vec![NetClient::new(hub.client(), SCHEMA).with_credential(credential)];
    steps(&mut server, &mut again, 4);
    assert_eq!(
        refused(&again[0]),
        Some(&Refusal::Token(TokenError::Replayed))
    );
    assert_eq!(server.clients(), [PeerId(1)]);
}

#[test]
fn forged_altered_misdirected_and_expired_tokens_are_refused() {
    let hub = LoopbackHub::new();
    let mut server = secure_server(&hub, gate());
    let now = unix_seconds();
    let stranger = TokenKey::from_bytes([0x13; 32]);
    let mut forged = stranger.issue(AUDIENCE, 5, now, ISSUED_LIFETIME);
    let unknown = Credential::Token(forged.clone());
    forged.key_id = backend().id();
    let mut altered = backend().issue(AUDIENCE, 5, now, ISSUED_LIFETIME);
    altered.subject = 6;
    let cases = [
        (unknown, TokenError::UnknownKey),
        (Credential::Token(forged), TokenError::BadSignature),
        (Credential::Token(altered), TokenError::BadSignature),
        (
            Credential::Token(backend().issue(AUDIENCE + 1, 5, now, ISSUED_LIFETIME)),
            TokenError::WrongServer,
        ),
        (
            Credential::Token(backend().issue(AUDIENCE, 5, now - 3600, ISSUED_LIFETIME)),
            TokenError::Expired,
        ),
    ];
    for (credential, error) in cases {
        let mut client = vec![NetClient::new(hub.client(), SCHEMA).with_credential(credential)];
        steps(&mut server, &mut client, 4);
        assert_eq!(
            refused(&client[0]),
            Some(&Refusal::Token(error)),
            "{error:?}"
        );
        assert_eq!(refusals(&mut server), [Refusal::Token(error)]);
    }
    assert!(server.clients().is_empty());
}

#[test]
fn an_open_server_admits_anyone_and_ignores_credentials() {
    let hub = LoopbackHub::new();
    let mut server = NetServer::new(hub.server().unwrap(), NetConfig::default(), SCHEMA);
    assert!(!server.admission().is_secure());
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA),
        NetClient::new(hub.client(), SCHEMA).with_credential(token(9)),
    ];
    steps(&mut server, &mut clients, 3);
    assert!(clients.iter().all(NetClient::is_joined));
}

/// Polls left before each user's answer and whether it is valid; the users whose sessions were
/// ended.
type StoreState = (HashMap<u64, (u32, bool)>, Vec<u64>);

/// A store standing in for Steam's ticket check: a ticket is valid when it reads
/// `ticket for <user>`, and the answer comes `delay` polls after the check starts.
#[derive(Debug, Clone, Default)]
struct Store {
    delay: u32,
    /// Polls left before each user's answer, and the users whose sessions were ended.
    state: Arc<Mutex<StoreState>>,
}

impl TicketCheck for Store {
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        if ticket.is_empty() {
            return Err("an empty ticket".into());
        }
        let valid = ticket == format!("ticket for {user}").as_bytes();
        self.state
            .lock()
            .unwrap()
            .0
            .insert(user, (self.delay, valid));
        Ok(())
    }
    fn poll(&mut self, user: u64) -> TicketState {
        let mut state = self.state.lock().unwrap();
        match state.0.get_mut(&user) {
            Some((0, true)) => TicketState::Valid,
            Some((0, false)) => TicketState::Invalid("the ticket is not theirs".into()),
            Some((left, _)) => {
                *left -= 1;
                TicketState::Pending
            }
            None => TicketState::Invalid("never begun".into()),
        }
    }
    fn end(&mut self, user: u64) {
        self.state.lock().unwrap().1.push(user);
    }
}

fn ticket(user: u64, text: &str) -> Credential {
    Credential::Ticket {
        user,
        ticket: text.as_bytes().to_vec(),
    }
}

#[test]
fn a_checked_ticket_becomes_a_token_and_the_client_joins() {
    let hub = LoopbackHub::new();
    let store = Store {
        delay: 5,
        ..Default::default()
    };
    let mut server = secure_server(&hub, gate().with_tickets(Box::new(store.clone())));
    let user = 76_561_198_000_000_007;
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA)
            .with_credential(ticket(user, &format!("ticket for {user}"))),
    ];
    steps(&mut server, &mut clients, 12);
    assert!(clients[0].is_joined(), "{:?}", clients[0].state());
    // It said hello again with the token the host signed for it, for this server and player.
    let Credential::Token(issued) = clients[0].credential() else {
        panic!(
            "the ticket was replaced by a token: {:?}",
            clients[0].credential()
        );
    };
    assert_eq!(issued.subject, user);
    assert_eq!(issued.audience, AUDIENCE);
    assert_eq!(
        issued.expires_at - issued.issued_at,
        ISSUED_LIFETIME.as_secs()
    );
    // The store hears when the player goes.
    clients[0].disconnect();
    steps(&mut server, &mut clients, 3);
    assert_eq!(store.state.lock().unwrap().1, [user]);
}

/// A store that takes longer than a handshake's five seconds (but less than the ticket's ten)
/// still lets the client in: its second hello has a handshake's time of its own.
#[test]
fn a_slow_store_still_lets_the_client_say_hello_again() {
    let hub = LoopbackHub::new();
    let store = Store {
        delay: 400, // 6.4 s of 16 ms frames
        ..Default::default()
    };
    let mut server = secure_server(&hub, gate().with_tickets(Box::new(store)));
    let user = 5;
    let mut clients =
        vec![NetClient::new(hub.client(), SCHEMA).with_credential(ticket(user, "ticket for 5"))];
    steps(&mut server, &mut clients, 410);
    assert!(clients[0].is_joined(), "{:?}", clients[0].state());
}

#[test]
fn a_ticket_the_store_does_not_vouch_for_is_refused() {
    let hub = LoopbackHub::new();
    let store = Store::default();
    let mut server = secure_server(&hub, gate().with_tickets(Box::new(store.clone())));
    // Someone else's ticket, an empty one, and none checked at all on a server with no store.
    let mut liar =
        vec![NetClient::new(hub.client(), SCHEMA).with_credential(ticket(1, "ticket for 2"))];
    steps(&mut server, &mut liar, 5);
    assert_eq!(refused(&liar[0]), Some(&Refusal::Ticket));
    assert!(
        liar[0].credential() == &ticket(1, "ticket for 2"),
        "no token was issued"
    );
    assert_eq!(
        store.state.lock().unwrap().1,
        [1],
        "the store's session ended"
    );
    let hub2 = LoopbackHub::new();
    let mut storeless = secure_server(&hub2, gate());
    let mut client =
        vec![NetClient::new(hub2.client(), SCHEMA).with_credential(ticket(3, "ticket for 3"))];
    steps(&mut storeless, &mut client, 5);
    assert_eq!(refused(&client[0]), Some(&Refusal::Ticket));
}

#[test]
fn a_store_that_never_answers_runs_out_the_ticket_time() {
    let hub = LoopbackHub::new();
    let store = Store {
        delay: u32::MAX,
        ..Default::default()
    };
    let mut server = secure_server(&hub, gate().with_tickets(Box::new(store)));
    let mut clients =
        vec![NetClient::new(hub.client(), SCHEMA).with_credential(ticket(4, "ticket for 4"))];
    let frames = (TICKET_TIMEOUT.as_millis() / TICK.as_millis()) as usize;
    steps(&mut server, &mut clients, frames - 10);
    assert_eq!(
        *clients[0].state(),
        ClientState::Handshaking,
        "still waiting"
    );
    steps(&mut server, &mut clients, 20);
    assert_eq!(refused(&clients[0]), Some(&Refusal::Ticket));
}

#[test]
fn a_client_back_for_its_own_seat_needs_no_new_token() {
    let hub = LoopbackHub::new();
    hub.set_timeout(Some(Duration::from_secs(1)));
    let mut server = secure_server(&hub, gate());
    let mut clients = vec![NetClient::new(hub.client(), SCHEMA).with_credential(token(1))];
    steps(&mut server, &mut clients, 3);
    assert!(clients[0].is_joined());
    let ticket = clients[0].rejoin_ticket().expect("a rejoin ticket");
    hub.set_conditions(
        PeerId(1),
        NetworkConditions {
            loss: 1.0,
            ..NetworkConditions::PERFECT
        },
    );
    for _ in 0..80 {
        let _ = server
            .transport_mut()
            .send(PeerId(1), Channel::Unreliable, b"keepalive");
        step(&mut server, &mut clients);
    }
    assert_eq!(server.away_clients(), [PeerId(1)]);
    // Back with the rejoin ticket and the spent token it joined with.
    let spent = clients[0].credential().clone();
    let mut back = vec![
        NetClient::new(hub.client(), SCHEMA)
            .with_rejoin(ticket)
            .with_credential(spent.clone()),
    ];
    steps(&mut server, &mut back, 3);
    assert!(back[0].is_joined(), "{:?}", back[0].state());
    assert!(
        std::iter::from_fn(|| server.poll_event())
            .any(|e| matches!(e, SessionEvent::Rejoined { old: PeerId(1), .. }))
    );
    // A stranger with the spent token and no seat is turned away.
    let mut stranger = vec![NetClient::new(hub.client(), SCHEMA).with_credential(spent)];
    steps(&mut server, &mut stranger, 4);
    assert_eq!(
        refused(&stranger[0]),
        Some(&Refusal::Token(TokenError::Replayed))
    );
}

#[test]
fn a_host_signs_tokens_for_its_own_server_only() {
    let hub = LoopbackHub::new();
    let gate = gate();
    let issued = gate.issue(77, ISSUED_LIFETIME);
    let mut server = secure_server(&hub, gate);
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA).with_credential(Credential::Token(issued.clone())),
    ];
    steps(&mut server, &mut clients, 3);
    assert!(clients[0].is_joined());
    // Another host's gate does not know this one's key.
    let hub2 = LoopbackHub::new();
    let mut other = secure_server(&hub2, TokenGate::new());
    let mut client =
        vec![
            NetClient::new(hub2.client(), SCHEMA).with_credential(Credential::Token(
                server.token_gate().unwrap().issue(78, ISSUED_LIFETIME),
            )),
        ];
    steps(&mut other, &mut client, 4);
    assert_eq!(
        refused(&client[0]),
        Some(&Refusal::Token(TokenError::UnknownKey))
    );
}
