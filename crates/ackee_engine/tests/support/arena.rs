//! The net_arena sample in networked tests: games built from its scene and a module, bots
//! driven by input recorded by tick, and the replicated state of a world.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::ReplicationRegistry;
use ackee_engine::net::auth::unix_seconds;
use ackee_engine::net::snapshot::EntityValues;
use ackee_engine::net::{Admission, Credential, TokenGate, TokenKey};
use ackee_engine::net::{
    LoopbackHub, NetConfig, NetEntityMap, NetId, NetRole, NetworkConditions, Owner, PeerId,
    Replicated,
};
use ackee_engine::netplay::TickInputReplay;
use ackee_engine::netplay::{ClientSession, NetCredential, start_client, start_server_with};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_project::Project;
use std::time::Duration;

use super::{root, scratch};

/// The sample's scene with `module`, the project's collision layers and `net`.
pub fn game(module: &Path, save: &str, net: NetConfig) -> Simulation {
    let samples = root().join("samples");
    let project = Project::load(&samples.join("net_arena_rust")).unwrap();
    let layers = &project.manifest.physics.layers;
    let assets = samples.join("net_arena_assets");
    let mut app = App::new();
    app.load_module(module).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: scratch("net_arena", save),
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::new(&layers.names, &layers.ignore).unwrap(),
        net,
    });
    app.into_simulation().unwrap()
}

/// The sample's `[net]` settings.
pub fn project_net() -> NetConfig {
    let project = Project::load(&root().join("samples/net_arena_rust")).unwrap();
    let net = &project.manifest.net;
    NetConfig {
        tick_rate: net.tick_rate,
        snapshot_rate: net.snapshot_rate,
        port: net.port,
        max_clients: net.max_clients,
        rejoin_grace: std::time::Duration::from_secs(u64::from(net.rejoin_grace)),
        voice_chat: net.voice_chat,
        host_migration: net.host_migration,
        travel_timeout: std::time::Duration::from_secs(u64::from(net.travel_timeout)),
    }
}

/// Steps every game one frame, in order.
pub fn step(games: &mut [&mut Simulation]) {
    for game in games.iter_mut() {
        game.step().unwrap();
    }
}

/// Input for one client, by command tick.
#[derive(Debug, Default, Clone)]
pub struct Script {
    events: Vec<KeyEvent>,
}

impl Script {
    /// Holds `key` from `from` for `ticks` ticks.
    pub fn hold(mut self, key: KeyCode, from: u64, ticks: u64) -> Self {
        self.events.push(KeyEvent {
            frame: from,
            key,
            down: true,
        });
        self.events.push(KeyEvent {
            frame: from + ticks,
            key,
            down: false,
        });
        self
    }

    /// Presses `key` at `tick` (held for two ticks).
    pub fn tap(self, key: KeyCode, tick: u64) -> Self {
        self.hold(key, tick, 2)
    }

    pub fn recording(&self) -> InputRecording {
        let mut events = self.events.clone();
        events.sort_by_key(|e| e.frame);
        InputRecording {
            events,
            ..Default::default()
        }
    }

    /// Makes `game` (a client) play this script.
    pub fn install(&self, game: &mut Simulation) {
        game.world_mut()
            .insert_resource(TickInputReplay::new(self.recording()));
    }
}

/// Every replicated entity's values as the world holds them, by network id.
pub fn state(world: &World) -> BTreeMap<NetId, EntityValues> {
    let registry = world.resource::<ReplicationRegistry>().unwrap();
    let map = world.resource::<NetEntityMap>().unwrap();
    map.iter()
        .filter(|(_, entity)| world.has::<Replicated>(*entity))
        .map(|(id, entity)| {
            let values = registry
                .components_on(world, entity)
                .into_iter()
                .filter_map(|c| Some((c, registry.read(world, entity, c)?)))
                .collect();
            (id, values)
        })
        .collect()
}

/// The players in a world with their owners, by network id.
pub fn players(world: &World) -> BTreeMap<NetId, Owner> {
    world
        .query_ref::<(&NetId, &Name, &Replicated)>()
        .filter(|(_, name, _)| name.0 == "Player")
        .map(|(id, _, replicated)| (*id, replicated.owner))
        .collect()
}

/// The player a client owns.
pub fn player_of(world: &World, client: u64) -> Entity {
    let id = players(world)
        .into_iter()
        .find(|(_, owner)| *owner == Owner::Client(PeerId(client)))
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no player of client {client}"));
    world
        .resource::<NetEntityMap>()
        .unwrap()
        .entity(world, id)
        .unwrap()
}

/// When the bots start playing: long after both clients joined and their clocks settled.
pub const START: u64 = 300;
/// Frames each run lasts: the script, a death and respawn, and time to come to rest.
pub const FRAMES: usize = 1200;
/// The most corrections a client may make in a match. Each is something only the server
/// decides for the predicted player (spawn, pickup, hits, score, respawn): about eight.
pub const MAX_CORRECTIONS: u64 = 10;

/// A walks forward, strafes right past B and walks onto the first pickup, then stands still.
/// B turns towards where A stops and shoots it four times, which kills it; A respawns at
/// home.
pub fn duel() -> (Script, Script) {
    let a = Script::default()
        .hold(KeyCode::KeyW, START, 24)
        .hold(KeyCode::KeyD, START + 30, 96)
        .hold(KeyCode::KeyW, START + 130, 36);
    let mut b = Script::default().hold(KeyCode::ArrowRight, START + 170, 32);
    for shot in 0..4 {
        b = b.tap(KeyCode::Space, START + 220 + shot * 20);
    }
    (a, b)
}

/// A dedicated server and two bot clients (A joined first) playing [`duel`].
pub struct Match {
    pub server: Simulation,
    pub a: Simulation,
    pub b: Simulation,
}

impl Match {
    /// The server runs `server_module`, both clients `client_module`.
    pub fn start(
        server_module: &Path,
        client_module: &Path,
        net: NetConfig,
        conditions: NetworkConditions,
        seed: u64,
        label: &str,
    ) -> Match {
        Self::start_with(
            server_module,
            client_module,
            net,
            conditions,
            seed,
            label,
            None,
        )
    }

    /// As [`start`](Self::start), with a server that takes only connect tokens signed by
    /// `backend` when it is given, and clients that bring them (Phase 69c).
    pub fn start_with(
        server_module: &Path,
        client_module: &Path,
        net: NetConfig,
        conditions: NetworkConditions,
        seed: u64,
        label: &str,
        backend: Option<&TokenKey>,
    ) -> Match {
        let hub = LoopbackHub::with_seed(seed);
        let mut server = game(server_module, &format!("{label}_server"), net.clone());
        let mut a = game(client_module, &format!("{label}_a"), net.clone());
        let mut b = game(client_module, &format!("{label}_b"), net);
        let admission = match backend {
            Some(key) => Admission::Tokens(TokenGate::new().with_backend_key(key.clone())),
            None => Admission::Open,
        };
        if let Some(key) = backend {
            for (game, subject) in [(&mut a, 1), (&mut b, 2)] {
                let token = key.issue(0, subject, unix_seconds(), Duration::from_secs(60));
                game.world_mut()
                    .insert_resource(NetCredential(Credential::Token(token)));
            }
        }
        start_server_with(
            server.world_mut(),
            hub.server().unwrap(),
            NetRole::DedicatedServer,
            admission,
        )
        .unwrap();
        // A joins first, so it takes the first spawn point on every run.
        start_client(a.world_mut(), hub.client_with_conditions(conditions)).unwrap();
        while !a
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
        {
            step(&mut [&mut server, &mut a, &mut b]);
        }
        for _ in 0..30 {
            step(&mut [&mut server, &mut a, &mut b]);
        }
        start_client(b.world_mut(), hub.client_with_conditions(conditions)).unwrap();
        let (script_a, script_b) = duel();
        script_a.install(&mut a);
        script_b.install(&mut b);
        Match { server, a, b }
    }
}
