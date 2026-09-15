//! The net_arena sample played by a server and two bot clients over the loopback, with input
//! recorded by tick:
//! - with zero latency and a snapshot every tick, what each client holds equals what the
//!   server had, tick after tick, and the clients never mispredict their own movement
//!   (only what the server alone decides: pickups, hits, scores, respawns);
//! - over a bad link (150 ms latency, 20 ms jitter, 5% loss) the server ends in the same
//!   state as over a perfect one, the clients mispredict rarely, and remote entities never
//!   jump further than the teleport distance except through a teleport.

mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::net::snapshot::EntityValues;
use ackee_engine::net::{
    NetConfig, NetEntityMap, NetId, NetworkConditions, PeerId, Replicated, values_match,
};
use ackee_engine::netplay::{ClientSession, ServerSession, TELEPORT_DISTANCE};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;

use support::arena::{self, FRAMES, MAX_CORRECTIONS, Match, START};

fn client(game: &Simulation) -> &ClientSession {
    game.world().resource::<ClientSession>().unwrap()
}

fn player_int(game: &Simulation, client: u64, field: &str) -> i32 {
    let world = game.world();
    let player = arena::player_of(world, client);
    match world.resource::<ScriptHost>().unwrap().get_property(
        world,
        player,
        "net_arena.Player",
        field,
    ) {
        Some(PropertyValue::I32(v)) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn without_teleport_flag(world: &World, values: &EntityValues) -> EntityValues {
    let transform = world
        .resource::<ackee_engine::net::ReplicationRegistry>()
        .unwrap()
        .index_of("Transform");
    let mut values = values.clone();
    for (component, fields) in &mut values {
        if Some(*component) == transform
            && let Some(flag @ PropertyValue::Bool(_)) = fields.get_mut(2)
        {
            *flag = PropertyValue::Bool(false);
        }
    }
    values
}

#[test]
fn clients_hold_the_servers_state_every_tick() {
    let net = NetConfig {
        snapshot_rate: 60,
        ..arena::project_net()
    };
    let module = support::rust_module("net_arena_rust");
    let mut game = Match::start(
        &module,
        &module,
        net,
        NetworkConditions::PERFECT,
        1,
        "every_tick",
    );
    let mut history: BTreeMap<u64, BTreeMap<NetId, EntityValues>> = BTreeMap::new();
    let mut compared = [0u64; 2];
    let mut last_tick = [0u64; 2];
    let mut quiet = [(0u64, 0u64); 2];
    for frame in 0..FRAMES {
        arena::step(&mut [&mut game.server]);
        let tick = game
            .server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .tick();
        history.insert(tick, arena::state(game.server.world()));
        history.retain(|t, _| t + 8 >= tick);
        arena::step(&mut [&mut game.a, &mut game.b]);
        // Corrections when each bot's own movement starts and ends.
        let corrections = |game: &Simulation| client(game).prediction_stats.corrections;
        match tick {
            t if t == START => quiet[0].0 = corrections(&game.a),
            t if t == START + 140 => quiet[0].1 = corrections(&game.a),
            t if t == START + 168 => quiet[1].0 = corrections(&game.b),
            t if t == START + 215 => quiet[1].1 = corrections(&game.b),
            _ => {}
        }
        for (index, player) in [&game.a, &game.b].into_iter().enumerate() {
            let session = client(player);
            let Some(held) = session.server_tick else {
                continue;
            };
            if frame < 120 {
                continue;
            }
            assert_eq!(held, last_tick[index] + 1, "a snapshot for every tick");
            last_tick[index] = held;
            let server_state = &history[&held];
            for (id, values) in server_state {
                let mine = session
                    .replicated_values(*id)
                    .unwrap_or_else(|| panic!("client {index} lacks {id:?} at tick {held}"));
                // The teleport flag comes and goes with the server's acknowledgements, a tick
                // apart on each side; the pose it marks is compared.
                let mine = without_teleport_flag(player.world(), mine);
                let values = &without_teleport_flag(player.world(), values);
                assert!(
                    values_match(&mine, values),
                    "client {index}, {id:?} at tick {held}: {mine:?} vs {values:?}"
                );
            }
            compared[index] += 1;
        }
        if frame == 119 {
            for (index, player) in [&game.a, &game.b].into_iter().enumerate() {
                last_tick[index] = client(player).server_tick.unwrap();
            }
        }
    }
    assert!(
        compared.iter().all(|&c| c as usize >= FRAMES - 130),
        "{compared:?}"
    );
    // The script played out: A walked, took the pickup, died and came back; B scored.
    assert_eq!(player_int(&game.server, 2, "score"), 1);
    assert_eq!(player_int(&game.server, 1, "score"), 1, "the pickup");
    assert_eq!(player_int(&game.server, 1, "health"), 100);
    // The clients mispredicted only what the server alone decides (spawning, the pickup,
    // hits, the score, the respawn), never their own walking and turning.
    assert_eq!(quiet[0].0, quiet[0].1, "A's walk: {quiet:?}");
    assert_eq!(quiet[1].0, quiet[1].1, "B's turn: {quiet:?}");
}

/// The server's replicated state after a whole match, and each client's prediction and
/// interpolation record.
struct Outcome {
    state: BTreeMap<NetId, EntityValues>,
    corrections: [u64; 2],
    /// The furthest a remote entity moved in a frame, not counting teleports.
    largest_step: f32,
    /// Frames a remote entity moved further than the teleport distance, and teleports that
    /// arrived, per client.
    jumps: [u64; 2],
    teleports: [u64; 2],
    misses: [u64; 2],
}

fn play(conditions: NetworkConditions, seed: u64, label: &str) -> Outcome {
    let module = support::rust_module("net_arena_rust");
    let mut game = Match::start(
        &module,
        &module,
        arena::project_net(),
        conditions,
        seed,
        label,
    );
    let mut largest_step = 0.0f32;
    let mut jumps = [0u64; 2];
    let mut last: [BTreeMap<NetId, Vec3>; 2] = Default::default();
    for _ in 0..FRAMES {
        arena::step(&mut [&mut game.server, &mut game.a, &mut game.b]);
        // Remote entities a client shows interpolated move at most the teleport distance a
        // frame, except when a teleport snaps them.
        for (index, player) in [&game.a, &game.b].into_iter().enumerate() {
            let world = player.world();
            let session = client(player);
            let mine = session.session.client_id();
            let map = world.resource::<NetEntityMap>().unwrap();
            let mut now = BTreeMap::new();
            for (id, entity) in map.iter() {
                let Some(replicated) = world.get::<Replicated>(entity) else {
                    continue;
                };
                if !replicated.interpolate
                    || mine.is_some_and(|m| replicated.owner == ackee_engine::net::Owner::Client(m))
                {
                    continue;
                }
                let Some(transform) = world.get::<Transform>(entity) else {
                    continue;
                };
                if let Some(before) = last[index].get(&id) {
                    let step = before.distance(transform.translation);
                    if step > TELEPORT_DISTANCE {
                        jumps[index] += 1;
                    } else {
                        largest_step = largest_step.max(step);
                    }
                }
                now.insert(id, transform.translation);
            }
            last[index] = now;
        }
    }
    let server = game.server.world().resource::<ServerSession>().unwrap();
    let misses = [1, 2].map(|peer| server.input_stats(PeerId(peer)).map_or(0, |(_, m)| m));
    Outcome {
        state: arena::state(game.server.world()),
        corrections: [client(&game.a), client(&game.b)].map(|s| s.prediction_stats.corrections),
        largest_step,
        jumps,
        teleports: [client(&game.a), client(&game.b)].map(|s| s.interpolation_stats.teleports),
        misses,
    }
}

#[test]
fn a_bad_link_ends_where_a_perfect_one_does() {
    let perfect = play(NetworkConditions::PERFECT, 2, "perfect");
    let bad = play(
        NetworkConditions {
            latency: Duration::from_millis(150),
            jitter: Duration::from_millis(20),
            loss: 0.05,
            ..NetworkConditions::PERFECT
        },
        3,
        "bad",
    );
    assert_eq!(
        perfect.state.keys().collect::<Vec<_>>(),
        bad.state.keys().collect::<Vec<_>>()
    );
    for (id, values) in &perfect.state {
        let other = &bad.state[id];
        assert!(
            values_match(other, values),
            "{id:?}: perfect {values:?}, bad {other:?}"
        );
    }
    // The match played out the same way: A died once, so both runs saw its respawn.
    let player_values = |outcome: &Outcome| {
        outcome
            .state
            .values()
            .filter(|values| values.len() == 3)
            .count()
    };
    assert_eq!(player_values(&perfect), 2, "two players");
    for outcome in [&perfect, &bad] {
        // The server never had to repeat a command where input changed the outcome (a few
        // repeats of an idle command at the start are harmless), and the clients rarely
        // mispredicted: only what the server alone decides.
        assert!(
            outcome.corrections.iter().all(|&c| c <= MAX_CORRECTIONS),
            "{:?}",
            outcome.corrections
        );
        assert!(
            outcome.misses.iter().all(|&m| m <= 10),
            "{:?}",
            outcome.misses
        );
        // Remote entities moved smoothly: at most the teleport distance a frame, except
        // the snaps that teleports account for (A's respawn, seen by B).
        assert!(outcome.largest_step <= TELEPORT_DISTANCE);
        for index in 0..2 {
            assert!(
                outcome.jumps[index] <= outcome.teleports[index],
                "client {index}: {:?} jumps, {:?} teleports",
                outcome.jumps,
                outcome.teleports
            );
        }
        assert!(outcome.teleports[1] >= 1, "B saw A respawn");
    }
}
