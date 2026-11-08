//! ABI 1.51 engine functions (Phases 69b and 69c): a leaderboard's rows, the store's lobby
//! search, and why a server refused this client.
//!
//! The leaderboard and lobby calls go to the world's [`Services`] backend as the engine's own
//! `platform_services::request_scores`, `scores` and `search_lobbies` do: outside the run's
//! record, because what a store's board and lobbies hold differs between players and days. A
//! search's lobbies are kept in [`LobbySearchResults`] for the calls that read them. The
//! refusal comes through the [`crate::ConnectionApi`] the engine installs.

use ackee_abi_core::{OptOut, TextIn, TextOut};
use ackee_ecs::World;
use ackee_platform_services::{
    LeaderboardEntry, LobbyComparison, LobbyDistance, LobbyFilter, LobbyListing, LobbyQuery,
    LobbyValue, ScoreRange, Services,
};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::HostState;

/// Why there are no services where the engine installed none.
const NO_SERVICES: &str = "no services were installed";

/// The services, made (null) where the engine installed none.
fn services(world: &mut World) -> &mut Services {
    if world.resource::<Services>().is_none() {
        world.insert_resource(Services::null(NO_SERVICES));
    }
    world.resource_mut::<Services>().expect("inserted above")
}

/// The last lobby search's lobbies, in the store's order, kept for `lobby_search_result` and
/// `lobby_search_data` until the next search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LobbySearchResults(pub Vec<LobbyListing>);

/// A leaderboard range as the ABI gives it (`ACKEE_SCORES_*`); `None` for a range there is
/// not, a negative count, or a top range that is empty.
pub(crate) fn score_range(
    range: i32,
    first_or_before: i32,
    last_or_after: i32,
) -> Option<ScoreRange> {
    if range == ACKEE_SCORES_FRIENDS {
        return Some(ScoreRange::Friends);
    }
    let (a, b) = (
        u32::try_from(first_or_before).ok()?,
        u32::try_from(last_or_after).ok()?,
    );
    match range {
        ACKEE_SCORES_TOP => (a >= 1 && b >= a).then_some(ScoreRange::Top { first: a, last: b }),
        ACKEE_SCORES_AROUND_PLAYER => Some(ScoreRange::AroundPlayer {
            before: a,
            after: b,
        }),
        _ => None,
    }
}

pub(crate) fn leaderboard_request(
    _: &mut HostState,
    world: &mut World,
    board: &str,
    range: i32,
    first_or_before: i32,
    last_or_after: i32,
) -> bool {
    match score_range(range, first_or_before, last_or_after) {
        Some(range) if !board.is_empty() => services(world).backend.request_scores(board, range),
        _ => false,
    }
}

/// A board's rows as last downloaded, best first.
fn rows(world: &mut World, board: &str) -> Option<Vec<LeaderboardEntry>> {
    services(world).backend.scores(board)
}

pub(crate) fn leaderboard_count(_: &mut HostState, world: &mut World, board: &str) -> i32 {
    rows(world, board).map_or(-1, |rows| i32::try_from(rows.len()).unwrap_or(i32::MAX))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn leaderboard_entry(
    _: &mut HostState,
    world: &mut World,
    board: &str,
    index: u32,
    rank: OptOut<'_, u32>,
    score: OptOut<'_, i64>,
    name: TextOut<'_>,
    name_length: OptOut<'_, usize>,
) -> bool {
    let Some(row) = rows(world, board).and_then(|rows| rows.into_iter().nth(index as usize)) else {
        return false;
    };
    rank.set(row.rank);
    score.set(row.score);
    name_length.set(name.put(&row.user));
    true
}

/// A filter's comparison as the ABI gives it (`ACKEE_LOBBY_*`).
pub(crate) fn lobby_comparison(code: i32) -> Option<LobbyComparison> {
    Some(match code {
        ACKEE_LOBBY_LESS_OR_EQUAL => LobbyComparison::LessOrEqual,
        ACKEE_LOBBY_LESS => LobbyComparison::Less,
        ACKEE_LOBBY_EQUAL => LobbyComparison::Equal,
        ACKEE_LOBBY_GREATER => LobbyComparison::Greater,
        ACKEE_LOBBY_GREATER_OR_EQUAL => LobbyComparison::GreaterOrEqual,
        ACKEE_LOBBY_NOT_EQUAL => LobbyComparison::NotEqual,
        _ => return None,
    })
}

/// How far a search looks as the ABI gives it (`ACKEE_LOBBY_DISTANCE_*`): `Some(None)` for the
/// store's own reach, `None` for a distance there is not.
pub(crate) fn lobby_distance(code: i32) -> Option<Option<LobbyDistance>> {
    Some(match code {
        ACKEE_LOBBY_DISTANCE_ANY => None,
        ACKEE_LOBBY_DISTANCE_CLOSE => Some(LobbyDistance::Close),
        ACKEE_LOBBY_DISTANCE_DEFAULT => Some(LobbyDistance::Default),
        ACKEE_LOBBY_DISTANCE_FAR => Some(LobbyDistance::Far),
        ACKEE_LOBBY_DISTANCE_WORLDWIDE => Some(LobbyDistance::Worldwide),
        _ => return None,
    })
}

/// A module's query as the store takes it: `None` for a filter with no key, a comparison or a
/// distance there is not, or text that is not UTF-8.
fn lobby_query(query: &TextIn<'_, AckeeLobbyQuery>) -> Option<LobbyQuery> {
    let raw = query.value();
    let count = (raw.filter_count as usize).min(ACKEE_LOBBY_FILTERS_MAX);
    let mut filters = Vec::with_capacity(count);
    for (i, filter) in raw.filters.iter().take(count).enumerate() {
        let key = query.text(2 * i).filter(|key| !key.is_empty())?;
        let value = if filter.is_number {
            LobbyValue::Number(filter.number)
        } else {
            LobbyValue::Text(query.text(2 * i + 1)?.to_owned())
        };
        filters.push(LobbyFilter {
            key: key.to_owned(),
            comparison: lobby_comparison(filter.comparison)?,
            value,
        });
    }
    Some(LobbyQuery {
        filters,
        open_slots: (raw.open_slots > 0).then_some(raw.open_slots),
        distance: lobby_distance(raw.distance)?,
        max_results: (raw.max_results > 0).then_some(raw.max_results),
    })
}

/// Searches the store's lobbies and keeps what it found: how many, or -1 without an answer
/// (the results are then emptied).
pub(crate) fn search_lobbies(world: &mut World, query: &LobbyQuery) -> i32 {
    let found = services(world).backend.search_lobbies(query);
    let count = found
        .as_ref()
        .map_or(-1, |found| i32::try_from(found.len()).unwrap_or(i32::MAX));
    world.insert_resource(LobbySearchResults(found.unwrap_or_default()));
    count
}

pub(crate) fn lobby_search(
    _: &mut HostState,
    world: &mut World,
    query: TextIn<'_, AckeeLobbyQuery>,
) -> i32 {
    match lobby_query(&query) {
        Some(query) => search_lobbies(world, &query),
        None => -1,
    }
}

/// The last search's lobby `index`.
fn found(world: &World, index: u32) -> Option<&LobbyListing> {
    world
        .resource::<LobbySearchResults>()?
        .0
        .get(index as usize)
}

pub(crate) fn lobby_search_result(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    members: OptOut<'_, u32>,
    max_members: OptOut<'_, u32>,
) -> u64 {
    let Some(lobby) = found(world, index) else {
        return 0;
    };
    members.set(lobby.members);
    max_members.set(lobby.max_members);
    lobby.id
}

pub(crate) fn lobby_search_data(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    key: &str,
    out: TextOut<'_>,
) -> usize {
    match found(world, index).and_then(|lobby| lobby.data.get(key)) {
        Some(value) => out.put(value),
        None => 0,
    }
}

/// Why the server refused this client, through the engine's bridge; `None` without one or a
/// refusal.
pub(crate) fn refusal(state: &mut HostState, world: &mut World) -> Option<String> {
    state
        .script_host()
        .and_then(ScriptHost::connection_api)
        .and_then(|api| api.net_refusal(world))
}

pub(crate) fn net_refusal(state: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    refusal(state, world).map_or(0, |why| out.put(&why))
}
