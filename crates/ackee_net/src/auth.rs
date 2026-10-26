//! Connect tokens (Phase 69c, ADR 0096's amendment): who may join a server reachable from a
//! network.
//!
//! A server that others can reach (`ackee_server`, the player's `--listen`, a listen server over
//! a store's relay) admits only clients that bring a **connect token** in their hello. A token
//! is a short signed statement -- "`subject` may join server `audience` until `expires_at`" --
//! with a nonce, so each token admits one connection:
//!
//! | bytes | field |
//! |---|---|
//! | 1 | format version, [`TOKEN_VERSION`] |
//! | 4 | the signing key's id ([`TokenKey::id`]) |
//! | 8 | audience: the server it is for; 0 for any server a backend's key admits to |
//! | 8 | subject: the player (a Steam id, a backend's account number) |
//! | 8 | issued at, Unix seconds |
//! | 8 | expires at, Unix seconds |
//! | 16 | nonce |
//! | 32 | HMAC-SHA-256 of the above under the key, after the domain string `ackee join token` |
//!
//! Tokens come from one of two places:
//! - **A backend** (a matchmaker, a game's own service) holding a key the server shares
//!   (`--token-key <file>`). It signs tokens itself and hands them to players however it likes;
//!   `ackee token issue` signs one from the command line.
//! - **The host**, from a store's auth ticket: a client without a token sends its Steam session
//!   ticket in its hello instead ([`Credential::Ticket`]); the host has the store check it
//!   ([`TicketCheck`]), and only once the store says it is that player's does the host sign a
//!   token with its own key and send it back. The client then says hello again with the token.
//!
//! Either way the server checks the token at the handshake ([`TokenGate::verify`]): its
//! signature under a key it holds, its audience, its times (a minute's leeway for clocks) and
//! that its nonce was not used before. A client that brings nothing, a token that fails any
//! check or a ticket the store rejects is refused at the handshake and dropped, before it is
//! part of the game.
//!
//! A client rejoining its seat (Phase 61a) or a successor's adopted seat (61b) is admitted by
//! its rejoin token, which only an admitted client was ever given; its connect token was spent.
//!
//! HMAC-SHA-256 (`hmac-sha256`, already in the tree for rejoin tokens) rather than a signature
//! scheme: a server and the backend that issues for it share a secret, as netcode.io's servers
//! and matchmakers do, and no new dependency is needed. The version byte leaves room for a
//! public-key format if a game needs servers that cannot sign.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The format of tokens this build signs and reads.
pub const TOKEN_VERSION: u8 = 1;

/// Bytes in an encoded token.
pub const TOKEN_BYTES: usize = 1 + 4 + 8 * 4 + 16 + 32;

/// Bytes in a [`TokenKey`].
pub const KEY_BYTES: usize = 32;

/// The longest a token may be good for: a backend's tokens are for joining now, not for keeping.
pub const MAX_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// How far a token's issue time may be ahead of the server's clock.
pub const CLOCK_LEEWAY: Duration = Duration::from_secs(60);

/// How long a token the host signs for a checked ticket is good for: long enough to say hello
/// again, which the client does at once.
pub const ISSUED_LIFETIME: Duration = Duration::from_secs(60);

/// The longest store ticket a hello may carry (Steam's are a few hundred bytes; its API takes
/// a 1024-byte buffer).
pub const MAX_TICKET_BYTES: usize = 1024;

/// How many unexpired nonces a server remembers. Past that it refuses tokens rather than
/// forget one that could then be used again.
pub const MAX_REMEMBERED_NONCES: usize = 1 << 16;

const DOMAIN: &[u8] = b"ackee join token";

/// `N` bytes from the operating system's random source.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    if let Err(error) = getrandom::getrandom(&mut bytes) {
        // Every desktop system has one; a server without it must not hand out secrets anyone
        // could guess.
        panic!("no random source for keys and tokens: {error}");
    }
    bytes
}

/// The web player has no random source without a JavaScript backend (Phase 11): the standard
/// library's hasher keys, which its runtime seeds, are the best it has.
#[cfg(target_arch = "wasm32")]
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0; N];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_usize(i);
        let word = hasher.finish().to_le_bytes();
        chunk.copy_from_slice(&word[..chunk.len()]);
    }
    bytes
}

/// Seconds since the Unix epoch, the clock tokens are stamped with.
pub fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Whether two MACs are equal, in time that does not depend on where they differ.
fn same_mac(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A secret that signs connect tokens. Never sent anywhere; kept out of logs.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenKey([u8; KEY_BYTES]);

impl fmt::Debug for TokenKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TokenKey(id {:08x})", self.id())
    }
}

impl TokenKey {
    /// A fresh key from the operating system's random source.
    pub fn generate() -> Self {
        Self(random_bytes())
    }

    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// The key's id, which tokens name so a server holding several keys knows which to check
    /// with: the first four bytes of a SHA-256 of the key, which say nothing about it.
    pub fn id(&self) -> u32 {
        let mut hash = hmac_sha256::Hash::new();
        hash.update(b"ackee token key id");
        hash.update(self.0);
        let digest = hash.finalize();
        u32::from_le_bytes(digest[..4].try_into().expect("four bytes"))
    }

    /// The key as 64 hexadecimal digits, as a key file holds it.
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    /// A key from 64 hexadecimal digits.
    pub fn from_hex(text: &str) -> Result<Self, String> {
        let bytes = unhex(text).ok_or("a token key is 64 hexadecimal digits")?;
        let bytes: [u8; KEY_BYTES] = bytes
            .try_into()
            .map_err(|_| "a token key is 64 hexadecimal digits")?;
        Ok(Self(bytes))
    }

    /// Reads a key file: the key's 64 hexadecimal digits on a line of their own, with `#`
    /// comments and blank lines around them.
    pub fn read_file(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read the token key `{}`: {e}", path.display()))?;
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .ok_or_else(|| format!("`{}` holds no token key", path.display()))?;
        Self::from_hex(line).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    /// Writes the key to a key file, with a comment saying what it is.
    pub fn write_file(&self, path: &Path) -> Result<(), String> {
        let text = format!(
            "# An Ackee connect-token key (id {:08x}). Keep it secret: anyone holding it can let\n\
             # anyone into the servers that hold it.\n{}\n",
            self.id(),
            self.to_hex()
        );
        std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }

    /// Signs a token for `subject` to join `audience` (0: any server holding this key), good
    /// from `now` (Unix seconds) for `lifetime`, with this `nonce`.
    pub fn sign(
        &self,
        audience: u64,
        subject: u64,
        now: u64,
        lifetime: Duration,
        nonce: [u8; 16],
    ) -> JoinToken {
        let mut token = JoinToken {
            key_id: self.id(),
            audience,
            subject,
            issued_at: now,
            expires_at: now.saturating_add(lifetime.as_secs()),
            nonce,
            mac: [0; 32],
        };
        token.mac = self.mac(&token);
        token
    }

    /// As [`sign`](Self::sign), with a random nonce.
    pub fn issue(&self, audience: u64, subject: u64, now: u64, lifetime: Duration) -> JoinToken {
        self.sign(audience, subject, now, lifetime, random_bytes())
    }

    fn mac(&self, token: &JoinToken) -> [u8; 32] {
        let mut mac = hmac_sha256::HMAC::new(self.0);
        mac.update(DOMAIN);
        mac.update(&token.encode()[..TOKEN_BYTES - 32]);
        mac.finalize()
    }
}

/// A connect token: see the module's documentation.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinToken {
    pub key_id: u32,
    /// The server it is for; 0 for any server whose backend key signed it.
    pub audience: u64,
    /// Who it lets in.
    pub subject: u64,
    /// Unix seconds.
    pub issued_at: u64,
    /// Unix seconds.
    pub expires_at: u64,
    pub nonce: [u8; 16],
    pub mac: [u8; 32],
}

impl fmt::Debug for JoinToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The MAC and nonce are what make a token usable: neither goes into a log.
        f.debug_struct("JoinToken")
            .field("key_id", &format_args!("{:08x}", self.key_id))
            .field("audience", &self.audience)
            .field("subject", &self.subject)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl JoinToken {
    /// The token's [`TOKEN_BYTES`] bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(TOKEN_BYTES);
        bytes.push(TOKEN_VERSION);
        bytes.extend_from_slice(&self.key_id.to_le_bytes());
        bytes.extend_from_slice(&self.audience.to_le_bytes());
        bytes.extend_from_slice(&self.subject.to_le_bytes());
        bytes.extend_from_slice(&self.issued_at.to_le_bytes());
        bytes.extend_from_slice(&self.expires_at.to_le_bytes());
        bytes.extend_from_slice(&self.nonce);
        bytes.extend_from_slice(&self.mac);
        bytes
    }

    /// A token back from its bytes: exactly [`TOKEN_BYTES`] of them, of this build's format.
    /// Says nothing about whether it is genuine ([`TokenGate::verify`] does).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != TOKEN_BYTES || bytes[0] != TOKEN_VERSION {
            return None;
        }
        let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8"));
        Some(Self {
            key_id: u32::from_le_bytes(bytes[1..5].try_into().expect("4")),
            audience: u64_at(5),
            subject: u64_at(13),
            issued_at: u64_at(21),
            expires_at: u64_at(29),
            nonce: bytes[37..53].try_into().expect("16"),
            mac: bytes[53..85].try_into().expect("32"),
        })
    }

    /// The token as text to pass on a command line or in a file: `ackt1_` and its bytes in
    /// hexadecimal.
    pub fn to_text(&self) -> String {
        format!("ackt1_{}", hex(&self.encode()))
    }

    /// A token from [`to_text`](Self::to_text)'s form.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let bad = || "a connect token is `ackt1_` and 170 hexadecimal digits".to_owned();
        let digits = text.trim().strip_prefix("ackt1_").ok_or_else(bad)?;
        Self::decode(&unhex(digits).ok_or_else(bad)?).ok_or_else(bad)
    }
}

/// Why a token was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// Not a token of this build's format.
    Malformed,
    /// Signed with a key this server does not hold.
    UnknownKey,
    /// The signature does not match: forged or altered.
    BadSignature,
    /// For another server.
    WrongServer,
    /// Its time is up.
    Expired,
    /// Issued in the future, by more than [`CLOCK_LEEWAY`].
    NotYetValid,
    /// Good for longer than [`MAX_LIFETIME`].
    TooLong,
    /// Its nonce was used before.
    Replayed,
    /// The server remembers too many unexpired nonces to take another.
    Overloaded,
}

impl TokenError {
    /// The error's number on the wire (in a refusal).
    pub fn code(self) -> u8 {
        match self {
            Self::Malformed => 1,
            Self::UnknownKey => 2,
            Self::BadSignature => 3,
            Self::WrongServer => 4,
            Self::Expired => 5,
            Self::NotYetValid => 6,
            Self::TooLong => 7,
            Self::Replayed => 8,
            Self::Overloaded => 9,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::Malformed,
            2 => Self::UnknownKey,
            3 => Self::BadSignature,
            4 => Self::WrongServer,
            5 => Self::Expired,
            6 => Self::NotYetValid,
            7 => Self::TooLong,
            8 => Self::Replayed,
            9 => Self::Overloaded,
            _ => return None,
        })
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the connect token is not one this build reads",
            Self::UnknownKey => "the connect token was signed with a key this server does not hold",
            Self::BadSignature => {
                "the connect token's signature does not match (forged or altered)"
            }
            Self::WrongServer => "the connect token is for another server",
            Self::Expired => "the connect token has expired",
            Self::NotYetValid => "the connect token was issued in the future",
            Self::TooLong => "the connect token is good for longer than a server accepts",
            Self::Replayed => "the connect token was used before",
            Self::Overloaded => "the server is checking too many tokens at once",
        })
    }
}

/// What a client brings to its hello.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Credential {
    /// Nothing: a server that admits anyone (`--insecure`, an in-process loopback) lets it in;
    /// any other refuses it.
    #[default]
    None,
    /// A connect token, from a backend or from the host.
    Token(JoinToken),
    /// A store's auth ticket (Steam's session ticket), which the host turns into a token once
    /// the store has checked it.
    Ticket {
        /// Who the ticket says it is: the store's id for the player (a Steam id).
        user: u64,
        ticket: Vec<u8>,
    },
}

impl Credential {
    /// Appends the credential to a hello.
    pub(crate) fn encode_into(&self, bytes: &mut Vec<u8>) {
        match self {
            Credential::None => bytes.push(0),
            Credential::Token(token) => {
                bytes.push(1);
                bytes.extend_from_slice(&token.encode());
            }
            Credential::Ticket { user, ticket } => {
                bytes.push(2);
                bytes.extend_from_slice(&user.to_le_bytes());
                let len = u16::try_from(ticket.len().min(MAX_TICKET_BYTES)).expect("small");
                bytes.extend_from_slice(&len.to_le_bytes());
                bytes.extend_from_slice(&ticket[..usize::from(len)]);
            }
        }
    }

    /// Reads a credential from the rest of a hello: the rest must be exactly one.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let (&tag, rest) = bytes.split_first()?;
        match tag {
            0 if rest.is_empty() => Some(Credential::None),
            1 => JoinToken::decode(rest).map(Credential::Token),
            2 => {
                let user = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?);
                let len = usize::from(u16::from_le_bytes(rest.get(8..10)?.try_into().ok()?));
                let ticket = rest.get(10..)?;
                (len == ticket.len() && len <= MAX_TICKET_BYTES && len > 0).then(|| {
                    Credential::Ticket {
                        user,
                        ticket: ticket.to_vec(),
                    }
                })
            }
            _ => None,
        }
    }
}

/// Where a store's check of an auth ticket stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketState {
    /// The store has not answered yet.
    Pending,
    /// The ticket is the player's: they are who they say.
    Valid,
    /// The store turned it down, and why.
    Invalid(String),
}

/// A store that checks auth tickets for a host (Steam's `BeginAuthSession` and its
/// `ValidateAuthTicketResponse_t`): what [`TokenGate`] asks before signing a token for a
/// ticket. The engine gives it the platform services' checker.
pub trait TicketCheck: Send + Sync + fmt::Debug {
    /// Starts checking `ticket`, which says it is `user`'s. An error ends the check at once.
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String>;
    /// Where the check of `user`'s ticket stands.
    fn poll(&mut self, user: u64) -> TicketState;
    /// The player left, or was refused: the store may forget them.
    fn end(&mut self, user: u64);
}

/// A server's side of connect tokens: the keys it takes tokens from, its audience, the nonces
/// already used, and the store that checks tickets, if any.
pub struct TokenGate {
    /// The host's own key, which signs tokens for checked tickets; always accepted.
    own: TokenKey,
    /// Backends' keys: accepted for this audience or for audience 0.
    backends: Vec<TokenKey>,
    audience: u64,
    used: HashMap<[u8; 16], u64>,
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    tickets: Option<Box<dyn TicketCheck>>,
}

impl fmt::Debug for TokenGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenGate")
            .field("own", &self.own)
            .field("backends", &self.backends)
            .field("audience", &format_args!("{:016x}", self.audience))
            .field("used", &self.used.len())
            .field("tickets", &self.tickets)
            .finish_non_exhaustive()
    }
}

impl Default for TokenGate {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenGate {
    /// A gate with a fresh key of its own and a random audience, on the wall clock: it admits
    /// only tokens it signs itself ([`issue`](Self::issue)) until given backends' keys or a
    /// ticket check.
    pub fn new() -> Self {
        let mut audience = 0;
        while audience == 0 {
            audience = u64::from_le_bytes(random_bytes());
        }
        Self {
            own: TokenKey::generate(),
            backends: Vec::new(),
            audience,
            used: HashMap::new(),
            clock: Box::new(unix_seconds),
            tickets: None,
        }
    }

    /// Takes tokens a backend signs with `key` as well.
    #[must_use]
    pub fn with_backend_key(mut self, key: TokenKey) -> Self {
        self.backends.push(key);
        self
    }

    /// Names this server `audience` (not 0), so a backend can sign tokens for it alone.
    #[must_use]
    pub fn with_audience(mut self, audience: u64) -> Self {
        if audience != 0 {
            self.audience = audience;
        }
        self
    }

    /// Has `check` turn clients' store tickets into tokens.
    #[must_use]
    pub fn with_tickets(mut self, check: Box<dyn TicketCheck>) -> Self {
        self.tickets = Some(check);
        self
    }

    /// Reads time from `clock` (Unix seconds) instead of the wall clock: for tests of expiry.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// The server's audience: what a token for it names.
    pub fn audience(&self) -> u64 {
        self.audience
    }

    /// Whether this gate checks store tickets.
    pub fn checks_tickets(&self) -> bool {
        self.tickets.is_some()
    }

    /// Signs a token for `subject` with this server's own key, for this server, good for
    /// `lifetime` from now: what a host hands a player over another channel, and what it sends
    /// back for a checked ticket.
    pub fn issue(&self, subject: u64, lifetime: Duration) -> JoinToken {
        self.own
            .issue(self.audience, subject, (self.clock)(), lifetime)
    }

    /// Checks a token, and spends its nonce: the subject it admits.
    pub fn verify(&mut self, token: &JoinToken) -> Result<u64, TokenError> {
        let now = (self.clock)();
        let key = if token.key_id == self.own.id() {
            if token.audience != self.audience {
                return Err(TokenError::WrongServer);
            }
            &self.own
        } else {
            let key = self
                .backends
                .iter()
                .find(|key| key.id() == token.key_id)
                .ok_or(TokenError::UnknownKey)?;
            if token.audience != self.audience && token.audience != 0 {
                return Err(TokenError::WrongServer);
            }
            key
        };
        if !same_mac(&key.mac(token), &token.mac) {
            return Err(TokenError::BadSignature);
        }
        if token.issued_at > now.saturating_add(CLOCK_LEEWAY.as_secs()) {
            return Err(TokenError::NotYetValid);
        }
        if token.expires_at < token.issued_at
            || token.expires_at - token.issued_at > MAX_LIFETIME.as_secs()
        {
            return Err(TokenError::TooLong);
        }
        if now > token.expires_at {
            return Err(TokenError::Expired);
        }
        self.used.retain(|_, expires| *expires >= now);
        if self.used.contains_key(&token.nonce) {
            return Err(TokenError::Replayed);
        }
        if self.used.len() >= MAX_REMEMBERED_NONCES {
            return Err(TokenError::Overloaded);
        }
        self.used.insert(token.nonce, token.expires_at);
        Ok(token.subject)
    }

    /// Starts the store's check of a client's ticket. An error when this gate checks no
    /// tickets or the store would not start.
    pub fn begin_ticket(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        match &mut self.tickets {
            Some(check) => check.begin(user, ticket),
            None => Err("this server takes no store tickets; bring a connect token".into()),
        }
    }

    /// Where the store's check of `user`'s ticket stands.
    pub fn poll_ticket(&mut self, user: u64) -> TicketState {
        match &mut self.tickets {
            Some(check) => check.poll(user),
            None => TicketState::Invalid("this server takes no store tickets".into()),
        }
    }

    /// The player whose ticket was checked has gone.
    pub fn end_ticket(&mut self, user: u64) {
        if let Some(check) = &mut self.tickets {
            check.end(user);
        }
    }
}

/// Decodes `bytes` as a connect token and checks it against a gate holding one fixed key, for
/// [`crate::fuzzing`]: whether it decoded. Whatever decodes encodes back to the same bytes, and
/// checking it never panics.
pub(crate) fn fuzz_token(bytes: &[u8]) -> bool {
    let token = JoinToken::decode(bytes);
    if let Some(token) = &token {
        assert_eq!(token.encode(), bytes, "{token:?} round-trips");
        let mut gate = fuzz_gate();
        let _ = gate.verify(token);
    }
    token.is_some()
}

/// The gate the fuzz target checks against: one fixed key and audience, a fixed clock.
pub(crate) fn fuzz_gate() -> TokenGate {
    TokenGate::new()
        .with_backend_key(TokenKey::from_bytes([7; KEY_BYTES]))
        .with_audience(0x00ac_ee00_0000_0069)
        .with_clock(|| 1_800_000_000)
}

/// Valid tokens for [`crate::fuzzing`]: signed with the fuzz gate's key, for its audience and
/// for any, one a little expired.
pub(crate) fn token_seeds() -> Vec<Vec<u8>> {
    let key = TokenKey::from_bytes([7; KEY_BYTES]);
    let now = 1_800_000_000;
    [
        key.sign(0x00ac_ee00_0000_0069, 42, now, ISSUED_LIFETIME, [1; 16]),
        key.sign(
            0,
            76_561_198_000_000_001,
            now - 30,
            ISSUED_LIFETIME,
            [2; 16],
        ),
        key.sign(
            0x00ac_ee00_0000_0069,
            7,
            now - 3600,
            ISSUED_LIFETIME,
            [3; 16],
        ),
    ]
    .iter()
    .map(JoinToken::encode)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn gate() -> (TokenGate, TokenKey) {
        let backend = TokenKey::from_bytes([9; KEY_BYTES]);
        let gate = TokenGate::new()
            .with_backend_key(backend.clone())
            .with_audience(0x1234)
            .with_clock(|| NOW);
        (gate, backend)
    }

    #[test]
    fn tokens_round_trip_as_bytes_and_text() {
        let key = TokenKey::generate();
        let token = key.issue(5, 6, NOW, ISSUED_LIFETIME);
        let bytes = token.encode();
        assert_eq!(bytes.len(), TOKEN_BYTES);
        assert_eq!(JoinToken::decode(&bytes), Some(token.clone()));
        assert_eq!(JoinToken::from_text(&token.to_text()), Ok(token.clone()));
        assert!(JoinToken::decode(&bytes[..TOKEN_BYTES - 1]).is_none());
        let mut other = bytes.clone();
        other[0] = 2;
        assert!(JoinToken::decode(&other).is_none(), "another version");
        assert!(JoinToken::from_text("ackt1_zz").is_err());
        assert!(
            !format!("{token:?}").contains(&hex(&token.mac)),
            "the MAC stays out of logs"
        );
    }

    #[test]
    fn keys_round_trip_through_files_and_hide_in_logs() {
        let key = TokenKey::generate();
        let dir = std::env::temp_dir().join(format!("ackee-key-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.key");
        key.write_file(&path).unwrap();
        assert_eq!(TokenKey::read_file(&path).unwrap(), key);
        assert!(!format!("{key:?}").contains(&key.to_hex()));
        assert!(TokenKey::from_hex("abcd").is_err());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn a_backends_token_admits_once() {
        let (mut gate, backend) = gate();
        let token = backend.sign(0x1234, 42, NOW, ISSUED_LIFETIME, [1; 16]);
        assert_eq!(gate.verify(&token), Ok(42));
        assert_eq!(gate.verify(&token), Err(TokenError::Replayed));
        let any = backend.sign(0, 43, NOW, ISSUED_LIFETIME, [2; 16]);
        assert_eq!(gate.verify(&any), Ok(43), "audience 0: any of its servers");
    }

    #[test]
    fn forged_altered_misdirected_and_expired_tokens_are_refused() {
        let (mut gate, backend) = gate();
        let stranger = TokenKey::from_bytes([1; KEY_BYTES]);
        let forged = stranger.sign(0x1234, 42, NOW, ISSUED_LIFETIME, [1; 16]);
        assert_eq!(gate.verify(&forged), Err(TokenError::UnknownKey));
        // A stranger's token passed off as the backend's.
        let mut forged = forged;
        forged.key_id = backend.id();
        assert_eq!(gate.verify(&forged), Err(TokenError::BadSignature));
        // A real token with its subject changed.
        let mut altered = backend.sign(0x1234, 42, NOW, ISSUED_LIFETIME, [2; 16]);
        altered.subject = 1;
        assert_eq!(gate.verify(&altered), Err(TokenError::BadSignature));
        let elsewhere = backend.sign(0x9999, 42, NOW, ISSUED_LIFETIME, [3; 16]);
        assert_eq!(gate.verify(&elsewhere), Err(TokenError::WrongServer));
        let old = backend.sign(0x1234, 42, NOW - 120, ISSUED_LIFETIME, [4; 16]);
        assert_eq!(gate.verify(&old), Err(TokenError::Expired));
        let future = backend.sign(0x1234, 42, NOW + 3600, ISSUED_LIFETIME, [5; 16]);
        assert_eq!(gate.verify(&future), Err(TokenError::NotYetValid));
        let forever = backend.sign(0x1234, 42, NOW, MAX_LIFETIME * 2, [6; 16]);
        assert_eq!(gate.verify(&forever), Err(TokenError::TooLong));
        // The host's own tokens are for this server only.
        let mut own = gate.issue(7, ISSUED_LIFETIME);
        assert_eq!(gate.verify(&own.clone()), Ok(7));
        own.audience = 0;
        assert_eq!(gate.verify(&own), Err(TokenError::WrongServer));
    }

    #[test]
    fn spent_nonces_are_forgotten_once_their_tokens_expire() {
        let now = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(NOW));
        let clock = now.clone();
        let backend = TokenKey::from_bytes([9; KEY_BYTES]);
        let mut gate = TokenGate::new()
            .with_backend_key(backend.clone())
            .with_clock(move || clock.load(std::sync::atomic::Ordering::SeqCst));
        let token = backend.sign(0, 1, NOW, ISSUED_LIFETIME, [1; 16]);
        assert_eq!(gate.verify(&token), Ok(1));
        now.store(NOW + 3600, std::sync::atomic::Ordering::SeqCst);
        let later = backend.sign(0, 2, NOW + 3600, ISSUED_LIFETIME, [2; 16]);
        assert_eq!(gate.verify(&later), Ok(2));
        assert_eq!(gate.used.len(), 1, "the first nonce is forgotten");
    }

    #[test]
    fn credentials_round_trip_and_reject_what_is_not_one() {
        let key = TokenKey::generate();
        for credential in [
            Credential::None,
            Credential::Token(key.issue(1, 2, NOW, ISSUED_LIFETIME)),
            Credential::Ticket {
                user: 76_561_198_000_000_001,
                ticket: vec![0xAB; 240],
            },
        ] {
            let mut bytes = Vec::new();
            credential.encode_into(&mut bytes);
            assert_eq!(Credential::decode(&bytes), Some(credential.clone()));
            assert_eq!(Credential::decode(&bytes[..bytes.len() - 1]), None);
            bytes.push(0);
            assert_eq!(Credential::decode(&bytes), None, "trailing bytes");
        }
        assert_eq!(Credential::decode(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(Credential::decode(&[3]), None);
    }

    #[test]
    fn the_fuzz_seeds_decode() {
        for seed in token_seeds() {
            assert!(fuzz_token(&seed));
        }
        let mut gate = fuzz_gate();
        let seeds = token_seeds();
        assert!(gate.verify(&JoinToken::decode(&seeds[0]).unwrap()).is_ok());
        assert_eq!(
            gate.verify(&JoinToken::decode(&seeds[2]).unwrap()),
            Err(TokenError::Expired)
        );
    }
}
