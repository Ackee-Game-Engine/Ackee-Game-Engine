//! Anti-cheat services (Phase 88e): what a game's networking hands an anti-cheat service and
//! what it hands back, whichever service it is.
//!
//! A client-side service watches the game's own process and sends the server what it sees; a
//! server-side one registers each joined client, reads what that client's service sent, and
//! may answer with a kick. The messages are opaque bytes the engine carries between the two
//! over the session (`ackee_net::wire::ANTI_CHEAT`, reliable ordered). Easy Anti-Cheat comes
//! through the EOS shim ([`crate::eos`]); [`NullAntiCheat`] is the default, which lets
//! everyone in and sends nothing, and [`TestAntiCheat`] stands in for a real service in tests.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;

/// What a server-side service decided about a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntiCheatAction {
    /// Disconnect the client, saying why.
    Kick { client: u64, reason: String },
}

/// The server's half: one per server.
pub trait AntiCheatServer: Send + Sync + Debug {
    /// The service's name: `null`, `test`, `eac`.
    fn backend(&self) -> &str;
    /// A client joined; `user` is who the store says it is (its id, or the token's subject).
    fn register(&mut self, client: u64, user: &str);
    /// A client left.
    fn unregister(&mut self, client: u64);
    /// A message from `client`'s service.
    fn receive(&mut self, client: u64, message: &[u8]);
    /// Once a frame.
    fn update(&mut self) {}
    /// The next message for a client's service.
    fn take_message(&mut self) -> Option<(u64, Vec<u8>)>;
    /// The next decision about a client.
    fn take_action(&mut self) -> Option<AntiCheatAction>;
}

/// The client's half: one per client.
pub trait AntiCheatClient: Send + Sync + Debug {
    fn backend(&self) -> &str;
    /// The session started (the client joined).
    fn begin(&mut self);
    /// The session ended.
    fn end(&mut self);
    /// A message from the server's service.
    fn receive(&mut self, message: &[u8]);
    /// Once a frame.
    fn update(&mut self) {}
    /// The next message for the server's service.
    fn take_message(&mut self) -> Option<Vec<u8>>;
    /// Something the service found wrong with this machine, to show the player.
    fn take_violation(&mut self) -> Option<String> {
        None
    }
}

/// No anti-cheat: every client is let in and nothing is sent.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullAntiCheat;

impl AntiCheatServer for NullAntiCheat {
    fn backend(&self) -> &str {
        "null"
    }
    fn register(&mut self, _: u64, _: &str) {}
    fn unregister(&mut self, _: u64) {}
    fn receive(&mut self, _: u64, _: &[u8]) {}
    fn take_message(&mut self) -> Option<(u64, Vec<u8>)> {
        None
    }
    fn take_action(&mut self) -> Option<AntiCheatAction> {
        None
    }
}

impl AntiCheatClient for NullAntiCheat {
    fn backend(&self) -> &str {
        "null"
    }
    fn begin(&mut self) {}
    fn end(&mut self) {}
    fn receive(&mut self, _: &[u8]) {}
    fn take_message(&mut self) -> Option<Vec<u8>> {
        None
    }
}

/// The first byte of a [`TestAntiCheat`] message: a challenge from the server, or a client's
/// answer (with whether its process is clean).
const CHALLENGE: u8 = b'?';
const ANSWER: u8 = b'!';

/// A stand-in anti-cheat service for tests: the server challenges each client it registers,
/// a client answers with whether it is "clean", and the server kicks a client that answers
/// that it is not, or that has not answered within `patience` updates.
#[derive(Debug, Clone)]
pub struct TestAntiCheat {
    /// On a client: what it answers.
    pub clean: bool,
    /// On a server: updates a client has to answer.
    pub patience: u32,
    challenged: BTreeMap<u64, u32>,
    outgoing: VecDeque<(u64, Vec<u8>)>,
    actions: VecDeque<AntiCheatAction>,
    began: bool,
}

impl TestAntiCheat {
    pub fn new(clean: bool) -> Self {
        Self {
            clean,
            patience: 120,
            challenged: BTreeMap::new(),
            outgoing: VecDeque::new(),
            actions: VecDeque::new(),
            began: false,
        }
    }

    /// Clients challenged and not yet answered.
    pub fn waiting(&self) -> Vec<u64> {
        self.challenged.keys().copied().collect()
    }
}

impl AntiCheatServer for TestAntiCheat {
    fn backend(&self) -> &str {
        "test"
    }
    fn register(&mut self, client: u64, _user: &str) {
        self.challenged.insert(client, 0);
        self.outgoing.push_back((client, vec![CHALLENGE]));
    }
    fn unregister(&mut self, client: u64) {
        self.challenged.remove(&client);
    }
    fn receive(&mut self, client: u64, message: &[u8]) {
        match message {
            [ANSWER, 1] => {
                self.challenged.remove(&client);
            }
            [ANSWER, _] => {
                self.challenged.remove(&client);
                self.actions.push_back(AntiCheatAction::Kick {
                    client,
                    reason: "the anti-cheat service found this machine's game modified".into(),
                });
            }
            _ => self.actions.push_back(AntiCheatAction::Kick {
                client,
                reason: "an anti-cheat message the service could not read".into(),
            }),
        }
    }
    fn update(&mut self) {
        let patience = self.patience;
        let mut late = Vec::new();
        for (client, waited) in &mut self.challenged {
            *waited += 1;
            if *waited > patience {
                late.push(*client);
            }
        }
        for client in late {
            self.challenged.remove(&client);
            self.actions.push_back(AntiCheatAction::Kick {
                client,
                reason: "no answer from the anti-cheat service".into(),
            });
        }
    }
    fn take_message(&mut self) -> Option<(u64, Vec<u8>)> {
        self.outgoing.pop_front()
    }
    fn take_action(&mut self) -> Option<AntiCheatAction> {
        self.actions.pop_front()
    }
}

impl AntiCheatClient for TestAntiCheat {
    fn backend(&self) -> &str {
        "test"
    }
    fn begin(&mut self) {
        self.began = true;
    }
    fn end(&mut self) {
        self.began = false;
    }
    fn receive(&mut self, message: &[u8]) {
        if self.began && message == [CHALLENGE] {
            self.outgoing
                .push_back((0, vec![ANSWER, u8::from(self.clean)]));
        }
    }
    fn take_message(&mut self) -> Option<Vec<u8>> {
        self.outgoing.pop_front().map(|(_, m)| m)
    }
    fn take_violation(&mut self) -> Option<String> {
        (!self.clean && self.began).then(|| "this game's files were changed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Carries one round of messages each way.
    fn exchange(server: &mut TestAntiCheat, clients: &mut [(u64, TestAntiCheat)]) {
        while let Some((to, message)) = AntiCheatServer::take_message(server) {
            if let Some((_, client)) = clients.iter_mut().find(|(id, _)| *id == to) {
                AntiCheatClient::receive(client, &message);
            }
        }
        for (id, client) in clients.iter_mut() {
            while let Some(message) = AntiCheatClient::take_message(client) {
                AntiCheatServer::receive(server, *id, &message);
            }
        }
    }

    #[test]
    fn a_modified_client_is_kicked_and_a_clean_one_stays() {
        let mut server = TestAntiCheat::new(true);
        let mut clients = vec![
            (1, TestAntiCheat::new(true)),
            (2, TestAntiCheat::new(false)),
        ];
        for (id, client) in &mut clients {
            client.begin();
            server.register(*id, "player");
        }
        exchange(&mut server, &mut clients);
        assert!(matches!(
            server.take_action(),
            Some(AntiCheatAction::Kick { client: 2, .. })
        ));
        assert_eq!(server.take_action(), None);
        assert!(clients[1].1.take_violation().is_some());
        assert!(server.waiting().is_empty());
    }

    #[test]
    fn a_client_without_a_service_is_kicked_when_its_answer_never_comes() {
        let mut server = TestAntiCheat::new(true);
        server.patience = 3;
        server.register(7, "player");
        for _ in 0..3 {
            AntiCheatServer::update(&mut server);
        }
        assert_eq!(server.take_action(), None);
        AntiCheatServer::update(&mut server);
        assert!(matches!(
            server.take_action(),
            Some(AntiCheatAction::Kick { client: 7, .. })
        ));
        // Garbage is a kick too.
        server.register(8, "player");
        AntiCheatServer::receive(&mut server, 8, b"nonsense");
        assert!(matches!(
            server.take_action(),
            Some(AntiCheatAction::Kick { client: 8, .. })
        ));
    }

    #[test]
    fn the_null_service_lets_everyone_in() {
        let mut server = NullAntiCheat;
        server.register(1, "x");
        AntiCheatServer::receive(&mut server, 1, b"anything");
        assert_eq!(AntiCheatServer::take_message(&mut server), None);
        assert_eq!(server.take_action(), None);
    }
}
