//! A leaderboard's rows, the store's lobby search and why a server refused this client (ABI
//! 1.51, Phases 69b and 69c).
//!
//! [`Context::request_scores`] asks the store for a range of a board's rows, and
//! [`Context::scores`] reads them once they arrive. [`Context::search_lobbies`] is a server
//! browser's search: lobbies whose data passes every filter, with places free. These are
//! outside the run's record: what a store's boards and lobbies hold differs between players and
//! days. [`Context::net_refusal`] says why the server turned this client away (another
//! version, a full server, no connect token).
//!
//! On an older host nothing is asked for or found, and nothing was refused.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// Which rows of a leaderboard to download ([`Context::request_scores`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreRange {
    /// Ranks `first` to `last`, from 1 (the best).
    Top { first: u32, last: u32 },
    /// The player's own row, with `before` rows above it and `after` below.
    AroundPlayer { before: u32, after: u32 },
    /// The player and their friends.
    Friends,
}

/// A row of a leaderboard: its rank (from 1), the player's name and score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardEntry {
    pub rank: u32,
    pub name: String,
    pub score: i64,
}

/// How a lobby search compares a lobby's data with a filter's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobbyComparison {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl LobbyComparison {
    fn raw(self) -> i32 {
        match self {
            Self::Equal => ACKEE_LOBBY_EQUAL,
            Self::NotEqual => ACKEE_LOBBY_NOT_EQUAL,
            Self::Less => ACKEE_LOBBY_LESS,
            Self::LessOrEqual => ACKEE_LOBBY_LESS_OR_EQUAL,
            Self::Greater => ACKEE_LOBBY_GREATER,
            Self::GreaterOrEqual => ACKEE_LOBBY_GREATER_OR_EQUAL,
        }
    }
}

/// A filter's value: text is compared as text, a number as a number (a lobby whose data is
/// not a number fails a number filter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyValue {
    Text(String),
    Number(i64),
}

/// One condition on a lobby's data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyFilter {
    pub key: String,
    pub comparison: LobbyComparison,
    pub value: LobbyValue,
}

/// How far afield a lobby search looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobbyDistance {
    Close,
    Default,
    Far,
    Worldwide,
}

/// What [`Context::search_lobbies`] looks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LobbyQuery {
    /// Every one must hold; at most eight (`ACKEE_LOBBY_FILTERS_MAX`).
    pub filters: Vec<LobbyFilter>,
    /// Lobbies with at least this many places free; zero for any.
    pub open_slots: u32,
    /// `None` for the store's own reach.
    pub distance: Option<LobbyDistance>,
    /// At most this many lobbies; zero for the store's limit.
    pub max_results: u32,
}

impl LobbyQuery {
    /// Adds a filter on text.
    #[must_use]
    pub fn text(mut self, key: &str, comparison: LobbyComparison, value: &str) -> Self {
        self.filters.push(LobbyFilter {
            key: key.to_owned(),
            comparison,
            value: LobbyValue::Text(value.to_owned()),
        });
        self
    }

    /// Adds a filter on a number.
    #[must_use]
    pub fn number(mut self, key: &str, comparison: LobbyComparison, value: i64) -> Self {
        self.filters.push(LobbyFilter {
            key: key.to_owned(),
            comparison,
            value: LobbyValue::Number(value),
        });
        self
    }
}

/// A lobby a search found: enough to choose one to join ([`Context::join_lobby`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyListing {
    pub id: u64,
    pub members: u32,
    pub max_members: u32,
    /// The lobby's data under the keys the search asked for, in their order; a key the lobby
    /// has not got is left out.
    pub data: Vec<(String, String)>,
}

impl LobbyListing {
    /// The lobby's data under `key`, if the search asked for it and the lobby has it.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.data
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

const NO_TEXT: AckeeStr = AckeeStr {
    data: std::ptr::null(),
    length: 0,
};

const NO_FILTER: AckeeLobbyFilter = AckeeLobbyFilter {
    key: NO_TEXT,
    comparison: ACKEE_LOBBY_EQUAL,
    is_number: false,
    text: NO_TEXT,
    number: 0,
};

impl Context<'_> {
    /// Whether the host has the ABI 1.51 leaderboard rows, lobby search and refusal.
    pub fn has_online_extras(&self) -> bool {
        self.api().abi_minor >= ACKEE_ONLINE_EXTRAS_MINOR
    }

    /// Asks the store for a range of `board`'s rows; [`Context::scores`] has them once they
    /// arrive. False without a store, for an empty top range, and on an older host.
    pub fn request_scores(&mut self, board: &str, range: ScoreRange) -> bool {
        if !self.has_online_extras() {
            return false;
        }
        let clamp = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let (code, a, b) = match range {
            ScoreRange::Top { first, last } => (ACKEE_SCORES_TOP, clamp(first), clamp(last)),
            ScoreRange::AroundPlayer { before, after } => {
                (ACKEE_SCORES_AROUND_PLAYER, clamp(before), clamp(after))
            }
            ScoreRange::Friends => (ACKEE_SCORES_FRIENDS, 0, 0),
        };
        host_call!(
            self,
            leaderboard_request,
            board.as_ptr().cast(),
            board.len(),
            code,
            a,
            b
        )
    }

    /// `board`'s rows as last downloaded, best first; `None` until any arrive, and on an
    /// older host.
    pub fn scores(&self, board: &str) -> Option<Vec<LeaderboardEntry>> {
        if !self.has_online_extras() {
            return None;
        }
        let count = host_call!(self, leaderboard_count, board.as_ptr().cast(), board.len());
        let count = u32::try_from(count).ok()?;
        let mut rows = Vec::with_capacity(count as usize);
        for index in 0..count {
            let (rank, score) = (std::cell::Cell::new(0u32), std::cell::Cell::new(0i64));
            let found = std::cell::Cell::new(false);
            let name = read_text(|buffer| {
                let length = std::cell::Cell::new(0usize);
                found.set(host_call!(
                    self,
                    leaderboard_entry,
                    board.as_ptr().cast(),
                    board.len(),
                    index,
                    rank.as_ptr(),
                    score.as_ptr(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    length.as_ptr()
                ));
                length.get()
            });
            if !found.get() {
                break;
            }
            rows.push(LeaderboardEntry {
                rank: rank.get(),
                name,
                score: score.get(),
            });
        }
        Some(rows)
    }

    /// The store's lobbies that `query` finds, each with its data under `keys`; `None` without
    /// a store or before it answers (search again later), for more than eight filters, and on
    /// an older host.
    pub fn search_lobbies(
        &mut self,
        query: &LobbyQuery,
        keys: &[&str],
    ) -> Option<Vec<LobbyListing>> {
        if !self.has_online_extras() || query.filters.len() > ACKEE_LOBBY_FILTERS_MAX {
            return None;
        }
        let mut raw = AckeeLobbyQuery {
            filters: [NO_FILTER; ACKEE_LOBBY_FILTERS_MAX],
            filter_count: query.filters.len() as u32,
            open_slots: query.open_slots,
            distance: match query.distance {
                None => ACKEE_LOBBY_DISTANCE_ANY,
                Some(LobbyDistance::Close) => ACKEE_LOBBY_DISTANCE_CLOSE,
                Some(LobbyDistance::Default) => ACKEE_LOBBY_DISTANCE_DEFAULT,
                Some(LobbyDistance::Far) => ACKEE_LOBBY_DISTANCE_FAR,
                Some(LobbyDistance::Worldwide) => ACKEE_LOBBY_DISTANCE_WORLDWIDE,
            },
            max_results: query.max_results,
        };
        for (slot, filter) in raw.filters.iter_mut().zip(&query.filters) {
            slot.key = abi_str(&filter.key);
            slot.comparison = filter.comparison.raw();
            match &filter.value {
                LobbyValue::Text(text) => slot.text = abi_str(text),
                LobbyValue::Number(number) => {
                    slot.is_number = true;
                    slot.number = *number;
                }
            }
        }
        let count = host_call!(self, lobby_search, &raw);
        let count = u32::try_from(count).ok()?;
        let mut found = Vec::with_capacity(count as usize);
        for index in 0..count {
            let (mut members, mut max_members) = (0u32, 0u32);
            let id = host_call!(
                self,
                lobby_search_result,
                index,
                &mut members,
                &mut max_members
            );
            if id == 0 {
                break;
            }
            let data = keys
                .iter()
                .filter_map(|key| {
                    let value = read_text(|buffer| {
                        host_call!(
                            self,
                            lobby_search_data,
                            index,
                            key.as_ptr().cast(),
                            key.len(),
                            buffer.as_mut_ptr().cast(),
                            buffer.len()
                        )
                    });
                    (!value.is_empty()).then(|| ((*key).to_owned(), value))
                })
                .collect();
            found.push(LobbyListing {
                id,
                members,
                max_members,
                data,
            });
        }
        Some(found)
    }

    /// Why the server refused this client the last time it tried; `None` when it was not
    /// refused, and on an older host.
    pub fn net_refusal(&self) -> Option<String> {
        if !self.has_online_extras() {
            return None;
        }
        let why = read_text(|buffer| {
            host_call!(self, net_refusal, buffer.as_mut_ptr().cast(), buffer.len())
        });
        (!why.is_empty()).then_some(why)
    }
}
