//! A network of roads from one file (ABI 1.65, ADR 0166) in whole games: its roads are built where
//! a streaming source is and its lanes are there from the start, a save brings both back under the
//! ids they had, and a town tens of kilometres out is the town at the origin to the bit.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, GamePlugin, InputReplay, SaveSettings, capture_scene};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::{EntityDesc, FloatingOriginDesc, SceneFile, StreamingSourceDesc};
use ackee_engine::scene::road_network::RoadNetworkPlace;
use ackee_engine::scene::traffic::TrafficDriverDesc;
use ackee_engine::{App, Simulation};
use ackee_script_host::{
    RoadData, RoadJunctionData, RoadNetworkData, TrafficDriverData, WorldTraffic,
};

/// Blocks along a side, and metres along one.
const BLOCKS: u32 = 5;
const BLOCK: f64 = 200.0;

/// A town of streets on a grid with its corner at `(x, z)`.
fn town(x: f64, z: f64) -> String {
    let id = |i: u32, j: u32| 1 + i + j * (BLOCKS + 1);
    let (mut nodes, mut roads) = (String::new(), String::new());
    let mut road = 0;
    for j in 0..=BLOCKS {
        for i in 0..=BLOCKS {
            let at = (x + f64::from(i) * BLOCK, z + f64::from(j) * BLOCK);
            nodes += &format!("(id: {}, at: ({:?}, 2.0, {:?})),", id(i, j), at.0, at.1);
            for (to_i, to_j) in [(i + 1, j), (i, j + 1)] {
                if to_i <= BLOCKS && to_j <= BLOCKS {
                    road += 1;
                    let (from, to) = (id(i, j), id(to_i, to_j));
                    roads += &format!("(id: {road}, style: \"street\", from: {from}, to: {to}),");
                }
            }
        }
    }
    format!(
        "(styles: {{\"street\": (section: [(-5.0, 0.2, 1), (-4.0, 0.0, 0), (4.0, 0.0, 1), \
         (5.0, 0.2, 1)], stop_line: 0.4, lanes: Some(()), map: 3)}}, \
         nodes: [{nodes}], roads: [{roads}])"
    )
}

fn entity(id: u64, name: &str, at: [f32; 3]) -> EntityDesc {
    let mut entity = EntityDesc {
        id: Some(id),
        name: Some(name.into()),
        ..EntityDesc::default()
    };
    entity.transform.translation = at;
    entity
}

/// The town, a source at its corner and eleven cars, in a world whose origin is at the corner.
fn scene(reach: f32, corner: [f64; 3]) -> SceneFile {
    let mut scene = SceneFile::default();
    scene.environment.floating_origin = Some(FloatingOriginDesc::default());
    scene.world_origin = Some(corner);
    scene.entities.push(EntityDesc {
        streaming_source: Some(StreamingSourceDesc::default()),
        ..entity(1, "Player", [0.0, 2.0, 0.0])
    });
    // Before the network, whose lanes they are on all the same.
    for i in 0..11u32 {
        scene.entities.push(EntityDesc {
            traffic: Some(TrafficDriverDesc {
                lane: 1 + i * 9,
                distance: 20.0,
                seed: i + 1,
                ..TrafficDriverDesc::default()
            }),
            ..entity(10 + u64::from(i), "Car", [0.0; 3])
        });
    }
    scene.entities.push(EntityDesc {
        road_network: Some(RoadNetworkPlace {
            file: "town.roads.ron".into(),
            reach,
            ..RoadNetworkPlace::default()
        }),
        ..entity(2, "Town", [0.0; 3])
    });
    scene
}

fn start(dir: &Path, scene: &SceneFile, edits: bool) -> Simulation {
    std::fs::write(dir.join("level.ron"), scene.to_ron()).unwrap();
    let mut app = App::new();
    app.world_mut().insert_resource(SaveSettings {
        version: 1,
        world_edits: edits,
    });
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    app.into_simulation().unwrap()
}

fn game(test: &str, reach: f32, corner: [f64; 3]) -> (Simulation, PathBuf) {
    let dir = support::scratch("road_network", test);
    std::fs::write(dir.join("town.roads.ron"), town(corner[0], corner[2])).unwrap();
    (start(&dir, &scene(reach, corner), true), dir)
}

fn run(game: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        game.step().unwrap();
    }
}

fn network(world: &World) -> RoadNetworkData {
    *world.query_ref::<&RoadNetworkData>().next().unwrap()
}

fn built(world: &World) -> (usize, usize) {
    (
        world.query_ref::<&RoadData>().count(),
        world.query_ref::<&RoadJunctionData>().count(),
    )
}

fn named(world: &World, name: &str) -> Entity {
    (world.query_ref::<(Entity, &Name)>())
        .find(|(_, n)| n.0 == name)
        .map(|(entity, _)| entity)
        .unwrap()
}

fn lanes(world: &World) -> usize {
    let traffic = world.resource::<WorldTraffic>().unwrap();
    traffic.traffic.graph.len()
}

fn places(world: &World) -> Vec<[u32; 6]> {
    let mut all: Vec<[u32; 6]> = (world.query_ref::<(&TrafficDriverData, &Transform)>())
        .map(|(d, t)| {
            let at = t.translation.to_array().map(f32::to_bits);
            [
                d.lane,
                d.distance.to_bits(),
                d.speed.to_bits(),
                at[0],
                at[1],
                at[2],
            ]
        })
        .collect();
    all.sort_unstable();
    all
}

#[test]
fn roads_are_built_where_a_source_is_and_lanes_are_everywhere() {
    let (mut game, _) = game("reach", 250.0, [0.0; 3]);
    run(&mut game, 2);
    let all = network(game.world());
    assert_eq!((all.roads, all.junctions), (60, 36));
    assert!(all.length > 60.0 * 150.0 && all.length < 60.0 * 200.0);
    let laid = lanes(game.world());
    assert_eq!(laid, all.lanes as usize);
    // Two to a street and, at each of its corners, one from every street into every other.
    let corners = 4 * 2 + 4 * 4 * 6 + 16 * 12;
    assert_eq!(laid, 120 + corners);
    let near = built(game.world());
    assert!(near.0 >= 4 && near.0 < 20, "{near:?}");
    assert_eq!(all.built as usize, near.0 + near.1);

    // Across to the far corner: what was near goes, and as much comes.
    let player = named(game.world(), "Player");
    let far = (f64::from(BLOCKS) * BLOCK) as f32;
    (game.world_mut().get_mut::<Transform>(player).unwrap()).translation = Vec3::new(far, 2.0, far);
    run(&mut game, 12);
    let world = game.world();
    assert_eq!(
        built(world),
        near,
        "the town is the same from either corner"
    );
    let nearest = (world.query_ref::<(&RoadData, &Transform)>())
        .map(|(_, t)| t.translation.distance(Vec3::new(far, 2.0, far)))
        .fold(0.0, f32::max);
    assert!(nearest < 500.0, "{nearest}");
    assert_eq!(lanes(world), laid);

    // The cars drive on either way, over the junctions.
    run(&mut game, 1200);
    let lost = ackee_script_api::ACKEE_TRAFFIC_LOST;
    let cars: Vec<TrafficDriverData> = game
        .world()
        .query_ref::<&TrafficDriverData>()
        .copied()
        .collect();
    assert_eq!(cars.len(), 11);
    assert!(cars.iter().all(|car| car.state & lost == 0), "{cars:?}");

    // All of it goes with its entity.
    let town = named(game.world(), "Town");
    game.world_mut().despawn(town);
    run(&mut game, 2);
    assert_eq!(built(game.world()), (0, 0));
    assert_eq!(lanes(game.world()), 0);
}

#[test]
fn a_save_brings_a_network_back_under_the_ids_it_had() {
    for edits in [true, false] {
        let dir = support::scratch("road_network", if edits { "save" } else { "plain" });
        std::fs::write(dir.join("town.roads.ron"), town(0.0, 0.0)).unwrap();
        let mut game = start(&dir, &scene(0.0, [0.0; 3]), edits);
        run(&mut game, 300);
        let saved = capture_scene(game.world());
        let roads = saved
            .world_edits
            .as_ref()
            .map_or(0, |edits| edits.roads.len());
        assert_eq!(roads, 0, "the network builds its own");
        let town = (saved.entities.iter()).find_map(|e| e.road_network.clone());
        assert_eq!(town.unwrap().first_lane, 1);

        let mut back = start(&dir, &saved, edits);
        assert_eq!(places(game.world()), places(back.world()));
        assert_eq!(lanes(game.world()), lanes(back.world()));
        run(&mut back, 1);
        assert_eq!(built(game.world()), built(back.world()));
        run(&mut back, 299);
        run(&mut game, 300);
        assert_eq!(
            places(game.world()),
            places(back.world()),
            "and they drive on as they would have"
        );
    }
}

#[test]
fn a_town_fifty_kilometres_out_is_the_town_at_the_origin() {
    let (mut here, _) = game("here", 250.0, [0.0; 3]);
    let (mut there, _) = game("there", 250.0, [40_000.0, 0.0, -30_000.0]);
    run(&mut here, 600);
    run(&mut there, 600);
    assert_eq!(built(here.world()), built(there.world()));
    assert_eq!(places(here.world()), places(there.world()));
    let roads = |world: &World| {
        let mut all: Vec<[u32; 5]> = (world.query_ref::<(&RoadData, &Transform)>())
            .map(|(r, t)| {
                let [x, y, z] = t.translation.to_array().map(f32::to_bits);
                [x, y, z, r.length.to_bits(), r.width.to_bits()]
            })
            .collect();
        all.sort_unstable();
        all
    };
    assert_eq!(roads(here.world()), roads(there.world()));
}
