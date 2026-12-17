//! Scene travel (ADR 0157): a server changes its scene and its clients go with it, keeping
//! their ids, and the new scene's gameplay hears of each once it is there; nothing of the old
//! scene turns up in the new one; a client that joins from a menu goes where the server is; a
//! slow one is waited for without holding the game up, and no longer than it is given; and what
//! a client will not load, it says. Headless, the sessions stepped by hand.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{
    Channel, ClientState, LoopbackHub, NetConfig, NetId, NetRequest, NetRole, NetworkConditions,
    Owner, PeerId, Replicated, wire,
};
use ackee_engine::netplay::{
    ClientSession, NetRefusal, NetSecurity, NetState, ServerSession, host_udp, issue_token,
    join_udp, net_state, start_client, start_server,
};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::{EngineRequests, Name, PrefabRequest, SceneChange};
use ackee_engine::script_host::ScriptHost;
use ackee_engine::terrain::{TerrainAsset, TerrainLayer};

const FAR: NetworkConditions = NetworkConditions {
    latency: Duration::from_millis(80),
    jitter: Duration::from_millis(20),
    loss: 0.05,
    duplicate: 0.02,
    reorder: 0.05,
};

/// Three levels: a menu, a yard and a field with terrain. The yard and the field both have an
/// entity 5, a crate in one and a tower in the other, and a netter, the probe that counts the
/// clients it is told of. `bump` is how high the field's ground is, for an install that differs.
fn assets(test: &str, bump: u16) -> PathBuf {
    let dir = support::scratch("net_travel", test);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("menu.ron"),
        r#"(entities: [(id: Some(5), name: Some("Title"))])"#,
    )
    .unwrap();
    let netter = r#"(id: Some(9), name: Some("Match"), components: [(type: "probe_rust.Netter", properties: {})])"#;
    std::fs::write(
        dir.join("maps/yard.ron"),
        format!(
            r#"(entities: [
                (id: Some(5), name: Some("Crate"), transform: (translation: (1.0, 0.0, 0.0)), replicated: Some(())),
                {netter},
            ])"#
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("maps/field.ron"),
        format!(
            r#"(entities: [
                (id: Some(5), name: Some("Tower"), transform: (translation: (0.0, 9.0, 0.0)), replicated: Some(())),
                (id: Some(1), name: Some("Ground"), terrain: Some((asset: "terrain/field.terrain.ron", world_size: 64.0, height_scale: 10.0))),
                {netter},
            ])"#
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("maps/broken.ron"),
        r#"(entities: [(name: Some("Half"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("prefabs/flag.ron"),
        r#"(name: Some("Flag"), replicated: Some(()))"#,
    )
    .unwrap();
    TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| bump)
        .save(&dir.join("terrain/field.terrain.ron"))
        .unwrap();
    dir
}

fn game_with(dir: &Path, scene: &str, net: NetConfig) -> Simulation {
    let mut app = App::new();
    app.load_module(support::rust_module("probe_rust")).unwrap();
    app.set_fixed_delta(Some(Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join(scene),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net,
    });
    let mut game = app.into_simulation().unwrap();
    game.step().unwrap();
    game
}

fn game(dir: &Path, scene: &str) -> Simulation {
    game_with(dir, scene, NetConfig::default())
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

/// Steps until `done`, for at most ten seconds of game time.
fn until(games: &mut [&mut Simulation], what: &str, done: impl Fn(&[&mut Simulation]) -> bool) {
    for _ in 0..600 {
        step(games, 1);
        if done(games) {
            return;
        }
    }
    panic!("{what}, in ten seconds");
}

fn find(game: &Simulation, name: &str) -> Option<Entity> {
    game.world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(entity, _)| entity)
}

fn change_scene(game: &mut Simulation, path: &str) {
    game.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .change_scene = Some(path.to_owned());
}

fn spawn_flag(server: &mut Simulation, x: f32) -> Entity {
    let world = server.world_mut();
    let entity = world.spawn();
    world
        .resource_mut::<EngineRequests>()
        .unwrap()
        .prefabs
        .push(PrefabRequest {
            entity,
            path: "prefabs/flag.ron".into(),
            transform: Transform::from_xyz(x, 0.0, 0.0),
        });
    entity
}

fn client_id(game: &Simulation) -> Option<PeerId> {
    game.world()
        .resource::<ClientSession>()?
        .session
        .client_id()
}

/// The clients the level's netter was told of and not told had gone, as the probe writes them.
fn told(server: &Simulation) -> String {
    let world = server.world();
    let entity = find(server, "Match").expect("a level with a netter");
    match world.resource::<ScriptHost>().unwrap().get_property(
        world,
        entity,
        "probe_rust.Netter",
        "connected",
    ) {
        Some(PropertyValue::I32(n)) => n.to_string(),
        Some(PropertyValue::U32(n)) => n.to_string(),
        other => format!("{other:?}"),
    }
}

fn refusal(game: &Simulation) -> String {
    game.world()
        .resource::<NetRefusal>()
        .map(|r| r.0.clone())
        .unwrap_or_default()
}

fn clients(server: &Simulation) -> usize {
    server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .clients()
        .len()
}

#[test]
fn clients_go_where_the_server_goes_and_keep_their_ids() {
    let dir = assets("follow", 9000);
    let mut server = game(&dir, "maps/yard.ron");
    let mut near = game(&dir, "maps/yard.ron");
    let mut far = game(&dir, "maps/yard.ron");
    let hub = LoopbackHub::new();
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(near.world_mut(), hub.client()).unwrap();
    start_client(far.world_mut(), hub.client_with_conditions(FAR)).unwrap();
    let flag = spawn_flag(&mut server, 3.0);
    until(&mut [&mut server, &mut near, &mut far], "both join", |g| {
        find(g[1], "Flag").is_some() && find(g[2], "Flag").is_some()
    });
    assert_eq!(told(&server), "2");
    let ids = (client_id(&near).unwrap(), client_id(&far).unwrap());
    // The far client plays the crate, and the near one's world has its flag's id.
    let crate_entity = find(&server, "Crate").unwrap();
    server
        .world_mut()
        .get_mut::<Replicated>(crate_entity)
        .unwrap()
        .owner = Owner::Client(ids.1);
    step(&mut [&mut server, &mut near, &mut far], 30);
    let flag_id = *server.world().get::<NetId>(flag).unwrap();

    change_scene(&mut server, "maps/field.ron");
    // While it loads, gameplay on a client sees how far it is.
    let mut drawn = false;
    for _ in 0..600 {
        step(&mut [&mut server, &mut near, &mut far], 1);
        drawn |= near.world().resource::<SceneChange>().is_some();
        let both = find(&near, "Tower").is_some() && find(&far, "Tower").is_some();
        if both && clients(&server) == 2 {
            break;
        }
    }
    assert!(drawn, "a progress to draw a loading screen from");
    for (game, id) in [(&near, ids.0), (&far, ids.1)] {
        assert!(find(game, "Tower").is_some(), "in the field");
        assert!(find(game, "Crate").is_none() && find(game, "Flag").is_none());
        assert_eq!(client_id(game), Some(id), "the same client as before");
        assert!(
            !game
                .world()
                .resource::<ClientSession>()
                .unwrap()
                .travelling()
        );
        assert!(game.world().resource::<SceneChange>().is_none());
    }
    assert_eq!(told(&server), "2", "the field's gameplay has heard of both");

    // The field's entity 5 is nobody's and stands where the field puts it, and a flag spawned
    // here takes the id the yard's had without being taken for it.
    let again = spawn_flag(&mut server, -8.0);
    until(
        &mut [&mut server, &mut near, &mut far],
        "the new flag",
        |g| find(g[1], "Flag").is_some() && find(g[2], "Flag").is_some(),
    );
    assert_eq!(server.world().get::<NetId>(again), Some(&flag_id));
    step(&mut [&mut server, &mut near, &mut far], 60);
    for game in [&near, &far] {
        let tower = find(game, "Tower").unwrap();
        let world = game.world();
        assert_eq!(world.get::<Replicated>(tower).unwrap().owner, Owner::Server);
        let at = world.get::<Transform>(tower).unwrap().translation;
        assert!((at - Vec3::new(0.0, 9.0, 0.0)).length() < 0.01, "{at}");
        let flag = find(game, "Flag").unwrap();
        let at = world.get::<Transform>(flag).unwrap().translation;
        assert!((at.x - -8.0).abs() < 0.01, "{at}");
    }
    // And they follow what it does there.
    let tower = find(&server, "Tower").unwrap();
    server
        .world_mut()
        .get_mut::<Transform>(tower)
        .unwrap()
        .translation
        .y = 11.0;
    until(
        &mut [&mut server, &mut near, &mut far],
        "the tower rises",
        |g| {
            g[1..].iter().all(|game| {
                let tower = find(game, "Tower").unwrap();
                game.world().get::<Transform>(tower).unwrap().translation.y > 10.9
            })
        },
    );

    // The same scene again is another scene: a round that starts over.
    change_scene(&mut server, "maps/field.ron");
    until(
        &mut [&mut server, &mut near, &mut far],
        "the next round",
        |g| clients(g[0]) == 2 && g[1..].iter().all(|game| find(game, "Flag").is_none()),
    );
    assert_eq!(told(&server), "2");
    let kicked = server.world().resource::<ServerSession>().unwrap();
    assert_eq!((kicked.stats.offenses, kicked.stats.kicked), (0, 0));
}

/// Over UDP, from a menu: the welcome says where the server is, and the client goes there, also
/// after the server has moved. A client started in the level the server is in stays in it.
#[test]
fn a_client_joins_from_another_scene_over_udp() {
    let dir = assets("udp", 9000);
    let mut server = game(&dir, "maps/yard.ron");
    server.world_mut().insert_resource(NetSecurity::Insecure);
    let address = host_udp(
        server.world_mut(),
        "127.0.0.1:0".parse().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut early = game(&dir, "menu.ron");
    join_udp(early.world_mut(), address).unwrap();
    let wait =
        |games: &mut [&mut Simulation], what: &str, done: &dyn Fn(&[&mut Simulation]) -> bool| {
            for _ in 0..1500 {
                step(games, 1);
                if done(games) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("{what}");
        };
    wait(
        &mut [&mut server, &mut early],
        "from the menu to the yard",
        &|g| find(g[1], "Crate").is_some() && clients(g[0]) == 1,
    );
    assert!(find(&early, "Title").is_none());
    assert_eq!(told(&server), "1");

    change_scene(&mut server, "maps/field.ron");
    wait(&mut [&mut server, &mut early], "on to the field", &|g| {
        find(g[1], "Tower").is_some() && clients(g[0]) == 1
    });
    // One still in the yard, as a player whose launcher starts there is.
    let mut late = game(&dir, "maps/yard.ron");
    join_udp(late.world_mut(), address).unwrap();
    wait(
        &mut [&mut server, &mut early, &mut late],
        "straight to the field",
        &|g| find(g[2], "Tower").is_some() && clients(g[0]) == 2,
    );
    assert_eq!(told(&server), "2");

    // One already there is ready at once, its world the one it loaded.
    let mut there = game(&dir, "maps/field.ron");
    let ground = find(&there, "Ground").unwrap();
    join_udp(there.world_mut(), address).unwrap();
    wait(&mut [&mut server, &mut there], "a third", &|g| {
        clients(g[0]) == 3
    });
    assert_eq!(find(&there, "Ground"), Some(ground), "not loaded again");
}

#[test]
fn a_slow_client_holds_nobody_up_and_is_let_go() {
    let dir = assets("slow", 9000);
    let net = NetConfig {
        travel_timeout: Duration::from_secs(2),
        ..Default::default()
    };
    let mut server = game_with(&dir, "maps/yard.ron", net);
    let mut quick = game(&dir, "maps/yard.ron");
    let mut slow = game(&dir, "maps/yard.ron");
    let hub = LoopbackHub::new();
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(quick.world_mut(), hub.client()).unwrap();
    start_client(slow.world_mut(), hub.client()).unwrap();
    until(
        &mut [&mut server, &mut quick, &mut slow],
        "both join",
        |g| clients(g[0]) == 2,
    );
    change_scene(&mut server, "maps/field.ron");
    // The slow one's machine stands still from here.
    until(
        &mut [&mut server, &mut quick],
        "the quick one is there",
        |g| find(g[1], "Tower").is_some() && clients(g[0]) == 1,
    );
    assert_eq!(told(&server), "1");
    let joined = |server: &Simulation| {
        let session = server.world().resource::<ServerSession>().unwrap();
        session.session.joined().len()
    };
    assert_eq!(joined(&server), 2, "still waited for");
    step(&mut [&mut server, &mut quick], 130);
    assert_eq!(joined(&server), 1, "and let go after two seconds");
    assert_eq!(told(&server), "1", "which the field never heard of");
}

#[test]
fn a_client_says_why_it_cannot_follow() {
    let dir = assets("refuse", 9000);
    let other = assets("refuse_other", 12_000);
    std::fs::remove_file(other.join("menu.ron")).unwrap();
    std::fs::write(other.join("maps/yard.ron"), "(entities: [(name: ").unwrap();
    let serve = |scene: &str| {
        let mut server = game(&dir, scene);
        let hub = LoopbackHub::new();
        start_server(
            server.world_mut(),
            hub.server().unwrap(),
            NetRole::DedicatedServer,
        )
        .unwrap();
        let mut client = game(&other, "maps/field.ron");
        // As `join_udp` does, so that the server says where it is.
        start_client(client.world_mut(), hub.client()).unwrap();
        client
            .world_mut()
            .resource_mut::<ClientSession>()
            .unwrap()
            .session
            .follow();
        step(&mut [&mut server, &mut client], 60);
        let ended = matches!(
            client
                .world()
                .resource::<ClientSession>()
                .unwrap()
                .session
                .state(),
            ClientState::Ended(_)
        );
        assert!(ended, "{scene}");
        assert_eq!(clients(&server), 0, "{scene}");
        refusal(&client)
    };
    let why = serve("maps/field.ron");
    assert!(why.starts_with("terrain "), "{why}");
    let why = serve("menu.ron");
    assert_eq!(why, "this game has no scene `menu.ron`");
    let why = serve("maps/yard.ron");
    assert_eq!(why, "the server's scene `maps/yard.ron` does not load");
}

/// A server that is not one of ours names files a scene has no business being.
#[test]
fn a_client_loads_no_path_from_outside_its_assets() {
    let dir = assets("paths", 9000);
    std::fs::write(dir.parent().unwrap().join("secret.ron"), "(entities: [])").unwrap();
    for path in ["../secret.ron", "maps/../../secret.ron", "C:/secret.ron"] {
        let mut server = game(&dir, "maps/yard.ron");
        let mut client = game(&dir, "maps/yard.ron");
        let hub = LoopbackHub::new();
        start_server(
            server.world_mut(),
            hub.server().unwrap(),
            NetRole::DedicatedServer,
        )
        .unwrap();
        start_client(client.world_mut(), hub.client()).unwrap();
        step(&mut [&mut server, &mut client], 10);
        let peer = client_id(&client).unwrap();
        let mut message = vec![wire::TRAVEL];
        message.extend_from_slice(&1u32.to_le_bytes());
        message.extend_from_slice(&[0; 16]);
        message.extend_from_slice(path.as_bytes());
        let session = server.world_mut().resource_mut::<ServerSession>().unwrap();
        session
            .session
            .transport_mut()
            .send(peer, Channel::ReliableOrdered, &message)
            .unwrap();
        step(&mut [&mut server, &mut client], 10);
        assert_eq!(refusal(&client), format!("this game has no scene `{path}`"));
        assert!(find(&client, "Crate").is_some(), "where it was");
    }
}

/// What a menu does (ADR 0158): an address that nobody answers at is said so and leaves the
/// machine its own; a host that takes tokens refuses who has none and lets in who has one, and
/// takes it to its scene; and leaving gives the machine back, to load its menu in the same frame.
#[test]
fn gameplay_joins_hosts_and_leaves() {
    let dir = assets("join", 9000);
    let ask = |game: &mut Simulation, request: NetRequest| {
        game.world_mut().insert_resource(request);
        game.step().unwrap();
    };
    let connect = |port: u16, token: Option<String>| NetRequest::Connect {
        address: format!("127.0.0.1:{port}"),
        token,
    };
    let wait =
        |games: &mut [&mut Simulation], what: &str, done: &dyn Fn(&[&mut Simulation]) -> bool| {
            for _ in 0..1500 {
                step(games, 1);
                if done(games) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("{what}: {:?}", net_state(games[games.len() - 1].world()));
        };
    let state = |game: &Simulation| net_state(game.world());

    let mut host = game(&dir, "maps/field.ron");
    assert_eq!(state(&host), NetState::Offline);
    let free = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = free.local_addr().unwrap().port();
    ask(&mut host, NetRequest::Listen { port, open: false });
    assert_eq!(state(&host), NetState::Offline, "the port is taken");
    assert!(
        refusal(&host).contains("cannot listen"),
        "{}",
        refusal(&host)
    );
    drop(free);
    ask(&mut host, NetRequest::Listen { port, open: false });
    assert_eq!(state(&host), NetState::Hosting);
    let session = host.world().resource::<ServerSession>().unwrap();
    assert!(
        session.session.admission().is_secure(),
        "tokens, unless it is open"
    );

    let mut player = game(&dir, "menu.ron");
    ask(&mut player, connect(port, None));
    assert_eq!(state(&player), NetState::Connecting);
    wait(&mut [&mut host, &mut player], "turned away", &|g| {
        net_state(g[1].world()) == NetState::Offline
    });
    assert!(
        refusal(&player).contains("connect token"),
        "{}",
        refusal(&player)
    );
    assert_eq!(
        player.world().resource::<NetRole>(),
        Some(&NetRole::Standalone)
    );
    assert!(find(&player, "Title").is_some(), "in its menu still");

    let token = issue_token(host.world(), 7, Duration::from_secs(60)).unwrap();
    ask(&mut player, connect(port, Some(token.to_text())));
    let mut travelled = false;
    for _ in 0..1500 {
        step(&mut [&mut host, &mut player], 1);
        travelled |= state(&player) == NetState::Travelling;
        if state(&player) == NetState::Joined {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(travelled && refusal(&player).is_empty());
    assert!(find(&player, "Tower").is_some(), "in the host's scene");
    assert_eq!(player.world().resource::<NetRole>(), Some(&NetRole::Client));

    // Back to the menu, and out of the host's game, in one frame.
    change_scene(&mut player, "menu.ron");
    ask(&mut player, NetRequest::Disconnect);
    assert_eq!(state(&player), NetState::Offline);
    wait(&mut [&mut host, &mut player], "the host sees it go", &|g| {
        clients(g[0]) == 0
    });
    assert!(find(&player, "Title").is_some() && refusal(&player).is_empty());

    // A host that stops tells its players, who are their own again where they stand.
    let token = issue_token(host.world(), 7, Duration::from_secs(60)).unwrap();
    ask(&mut player, connect(port, Some(token.to_text())));
    wait(&mut [&mut host, &mut player], "in again", &|g| {
        net_state(g[1].world()) == NetState::Joined
    });
    ask(&mut host, NetRequest::Disconnect);
    assert_eq!(state(&host), NetState::Offline);
    wait(&mut [&mut host, &mut player], "the game is over", &|g| {
        net_state(g[1].world()) == NetState::Offline
    });
    assert_eq!(refusal(&player), "the server ended the game");
    assert!(find(&player, "Tower").is_some());

    // Open, because it was said so, and for that server alone.
    ask(&mut host, NetRequest::Listen { port, open: true });
    let session = host.world().resource::<ServerSession>().unwrap();
    assert!(!session.session.admission().is_secure());
    assert!(host.world().resource::<NetSecurity>().is_none());

    ask(
        &mut player,
        NetRequest::Connect {
            address: "no-such-host.invalid".into(),
            token: None,
        },
    );
    assert_eq!(state(&player), NetState::Connecting);
    wait(&mut [&mut player], "no such host", &|g| {
        net_state(g[0].world()) == NetState::Offline
    });
    assert!(
        refusal(&player).starts_with("cannot find `no-such-host.invalid`"),
        "{}",
        refusal(&player)
    );
}
