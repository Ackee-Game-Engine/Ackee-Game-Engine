//! Phase 69c in the engine: connect tokens change nothing a match does, and a server opened to
//! a network over UDP takes only clients with a token unless it is started insecure.

mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use ackee_engine::Simulation;
use ackee_engine::net::auth::unix_seconds;
use ackee_engine::net::{
    ClientState, Credential, LeaveReason, NetConfig, NetRole, NetworkConditions, Refusal,
    TokenError, TokenKey,
};
use ackee_engine::netplay::{
    ClientSession, NetCredential, NetSecurity, ServerSession, host_udp, issue_token, join_udp,
    server_audience, stop,
};

use support::arena::{self, FRAMES, Match};

/// The match the loopback tests play, open and with every client on a backend's token: the
/// server and both clients end in the same replicated state, value for value, and the scores
/// are the same. The tokens are spent at the handshake and nowhere after it.
#[test]
fn connect_tokens_change_nothing_the_match_does() {
    let module = support::rust_module("net_arena_rust");
    let backend = TokenKey::from_bytes([0x69; 32]);
    let play = |label: &str, backend: Option<&TokenKey>| {
        let mut game = Match::start_with(
            &module,
            &module,
            arena::project_net(),
            NetworkConditions::PERFECT,
            3,
            label,
            backend,
        );
        for _ in 0..FRAMES {
            arena::step(&mut [&mut game.server, &mut game.a, &mut game.b]);
        }
        let secure = game
            .server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .admission()
            .is_secure();
        (
            secure,
            arena::state(game.server.world()),
            arena::state(game.a.world()),
            arena::state(game.b.world()),
        )
    };
    let open = play("tokens_open", None);
    let secure = play("tokens_secure", Some(&backend));
    assert!(!open.0 && secure.0);
    assert!(!open.1.is_empty());
    assert_eq!(open.1, secure.1, "the server's state");
    assert_eq!(open.2, secure.2, "A's state");
    assert_eq!(open.3, secure.3, "B's state");
}

fn game(save: &str) -> Simulation {
    arena::game(
        &support::rust_module("net_arena_rust"),
        save,
        NetConfig::default(),
    )
}

fn state(game: &Simulation) -> ClientState {
    game.world()
        .resource::<ClientSession>()
        .unwrap()
        .session
        .state()
        .clone()
}

/// Steps every game in real time until `done` or eight seconds pass.
fn run_until(games: &mut [&mut Simulation], mut done: impl FnMut(&[&mut Simulation]) -> bool) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) && !done(games) {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn joined(game: &Simulation) -> bool {
    matches!(state(game), ClientState::Joined { .. })
}

fn refused(game: &Simulation) -> Option<Refusal> {
    match state(game) {
        ClientState::Ended(LeaveReason::Refused(refusal)) => Some(refusal),
        _ => None,
    }
}

/// `host_udp`, as `ackee_server` and the player's `--listen` call it: by default it takes only
/// tokens -- a client with nothing is refused at the handshake, one with a backend's token for
/// it joins, the host can sign one itself, and a token for another server is refused -- and
/// started insecure it takes anyone.
#[test]
fn a_udp_host_takes_only_tokens_unless_insecure() {
    let backend = TokenKey::from_bytes([0x42; 32]);
    let mut server = game("udp_tokens_server");
    server.world_mut().insert_resource(NetSecurity::Tokens {
        keys: vec![backend.clone()],
        audience: Some(0x0069_0069),
    });
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let address = host_udp(server.world_mut(), bind, NetRole::DedicatedServer).unwrap();
    assert_eq!(server_audience(server.world()), Some(0x0069_0069));

    let mut stranger = game("udp_tokens_stranger");
    join_udp(stranger.world_mut(), address).unwrap();
    let mut player = game("udp_tokens_player");
    let token = backend.issue(0x0069_0069, 7, unix_seconds(), Duration::from_secs(60));
    player
        .world_mut()
        .insert_resource(NetCredential(Credential::Token(token)));
    join_udp(player.world_mut(), address).unwrap();
    let mut misdirected = game("udp_tokens_misdirected");
    let elsewhere = backend.issue(0x1234, 8, unix_seconds(), Duration::from_secs(60));
    misdirected
        .world_mut()
        .insert_resource(NetCredential(Credential::Token(elsewhere)));
    join_udp(misdirected.world_mut(), address).unwrap();
    // A token the host signs and hands over another channel.
    let mut invited = game("udp_tokens_invited");
    let invite = issue_token(server.world(), 9, Duration::from_secs(60)).unwrap();
    invited
        .world_mut()
        .insert_resource(NetCredential(Credential::Token(invite)));
    join_udp(invited.world_mut(), address).unwrap();

    run_until(
        &mut [
            &mut server,
            &mut stranger,
            &mut player,
            &mut misdirected,
            &mut invited,
        ],
        |games| {
            refused(games[1]).is_some()
                && joined(games[2])
                && refused(games[3]).is_some()
                && joined(games[4])
        },
    );
    assert_eq!(refused(&stranger), Some(Refusal::Unauthenticated));
    // Gameplay hears why (ABI 1.51's `net_refusal`, through the engine's bridge).
    {
        use ackee_script_host::ConnectionApi;
        let bridge = ackee_engine::connection_api::EngineConnection;
        assert_eq!(
            bridge.net_refusal(stranger.world()),
            Some(Refusal::Unauthenticated.to_string())
        );
        assert_eq!(bridge.net_refusal(player.world()), None, "not refused");
    }
    assert!(joined(&player), "{:?}", state(&player));
    assert_eq!(
        refused(&misdirected),
        Some(Refusal::Token(TokenError::WrongServer))
    );
    assert!(joined(&invited), "{:?}", state(&invited));
    assert_eq!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .clients()
            .len(),
        2
    );
    for game in [&mut stranger, &mut player, &mut misdirected, &mut invited] {
        stop(game.world_mut());
    }
    stop(server.world_mut());

    // Insecure, for a LAN: anyone.
    let mut lan = game("udp_tokens_lan");
    lan.world_mut().insert_resource(NetSecurity::Insecure);
    let address = host_udp(lan.world_mut(), bind, NetRole::DedicatedServer).unwrap();
    assert_eq!(server_audience(lan.world()), None, "no tokens to name");
    let mut anyone = game("udp_tokens_anyone");
    join_udp(anyone.world_mut(), address).unwrap();
    run_until(&mut [&mut lan, &mut anyone], |games| joined(games[1]));
    assert!(joined(&anyone), "{:?}", state(&anyone));
    stop(anyone.world_mut());
    stop(lan.world_mut());
}

/// ABI 1.51: the host's `net.allow_cheats` reaches its clients in the welcome. A client's console
/// refuses a cheat command (here a gameplay module's) when the host does not allow cheats, and
/// runs it, queuing its line for gameplay, when the host does; a host that changes its mind
/// tells clients joining after.
#[test]
fn a_client_runs_cheats_only_when_the_host_allows_them() {
    use ackee_core::console::Session;
    use ackee_core::cvar::{self, Source};
    use ackee_engine::dev_console::{self, DevConsole};
    use ackee_engine::net::LoopbackHub;
    use ackee_engine::netplay::{start_client, start_server};
    use ackee_script_host::{ModuleCommand, ModuleConsole};

    let hub = LoopbackHub::with_seed(85);
    let mut server = game("cheats_server");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut strict = game("cheats_strict");
    start_client(strict.world_mut(), hub.client()).unwrap();
    for _ in 0..30 {
        server.step().unwrap();
        strict.step().unwrap();
    }
    assert!(joined(&strict));
    // Whatever another test left, this one starts with cheats off.
    cvar::reset("net.allow_cheats", Source::Console).unwrap();
    assert!(!cvar::flag("net.allow_cheats"));
    assert_eq!(
        dev_console::session_of(server.world()),
        Session::Host {
            allow_cheats: false
        }
    );

    cvar::set("net.allow_cheats", "true", Source::Console).unwrap();
    let mut lenient = game("cheats_lenient");
    start_client(lenient.world_mut(), hub.client()).unwrap();
    for _ in 0..30 {
        server.step().unwrap();
        strict.step().unwrap();
        lenient.step().unwrap();
    }
    cvar::reset("net.allow_cheats", Source::Console).unwrap();
    assert!(joined(&lenient));
    assert_eq!(
        dev_console::session_of(strict.world()),
        Session::Client { host_allows: false },
        "told before the host allowed cheats"
    );
    assert_eq!(
        dev_console::session_of(lenient.world()),
        Session::Client { host_allows: true }
    );

    for (client, allowed) in [(&mut strict, false), (&mut lenient, true)] {
        let world = client.world_mut();
        let mut module = ModuleConsole::default();
        assert!(module.register(ModuleCommand {
            name: "give".into(),
            usage: "<item>".into(),
            help: "gives the player something".into(),
            cheat: true,
        }));
        world.insert_resource(module);
        world.insert_resource(DevConsole::new(None));
        let out = dev_console::run_line(world, "give sword").unwrap();
        let queue = world.resource::<ModuleConsole>().unwrap().queue();
        let waiting = queue
            .lock()
            .unwrap()
            .get("give")
            .map_or(0, |lines| lines.len());
        if allowed {
            assert!(out.is_empty(), "{out:?}");
            assert_eq!(waiting, 1);
        } else {
            assert_eq!(
                out,
                [
                    "error: `give` is a cheat, and this networked session's host does not allow cheats"
                ]
            );
            assert_eq!(waiting, 0);
        }
    }
}
