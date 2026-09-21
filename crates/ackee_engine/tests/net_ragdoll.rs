//! Ragdolls over the loopback: a cosmetic ragdoll falls on the client from the server's
//! mode change and impulse and lands near the server's, and a replicated one shows the
//! server's pose.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::Simulation;
use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::{AnimationClip, Joint, JointPose, Skeleton};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, Replicated};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{GenerateOptions, Ragdoll, RagdollMode, RagdollNetwork, generate};
use ackee_engine::scene::{Name, SceneId};

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (30.0, 0.5, 30.0))))),
])"#;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_ragdoll_{}_{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

/// The humanoid the ragdoll crate's tests use (hips 0.9 m up, facing -Z), standing at `x`,
/// with a generated ragdoll, replicated under scene id `id` so both sides agree on it.
fn doll(world: &mut World, name: &str, id: u64, x: f32, network: RagdollNetwork) {
    let joints: [(&str, Option<usize>, [f32; 3]); 11] = [
        ("hips", None, [0.0, 0.9, 0.0]),
        ("spine", Some(0), [0.0, 1.05, 0.0]),
        ("head", Some(1), [0.0, 1.5, 0.0]),
        ("thigh.L", Some(0), [0.13, 0.85, 0.0]),
        ("shin.L", Some(3), [0.13, 0.45, 0.0]),
        ("thigh.R", Some(0), [-0.13, 0.85, 0.0]),
        ("shin.R", Some(5), [-0.13, 0.45, 0.0]),
        ("upperarm.L", Some(1), [0.3, 1.4, 0.0]),
        ("forearm.L", Some(7), [0.3, 1.1, 0.0]),
        ("upperarm.R", Some(1), [-0.3, 1.4, 0.0]),
        ("forearm.R", Some(9), [-0.3, 1.1, 0.0]),
    ];
    let position = |i: usize| Vec3::from(joints[i].2);
    let skeleton = Arc::new(Skeleton {
        joints: joints
            .iter()
            .enumerate()
            .map(|(i, (name, parent, _))| Joint {
                name: (*name).to_owned(),
                parent: *parent,
                rest: JointPose {
                    translation: position(i) - parent.map_or(Vec3::ZERO, position),
                    ..Default::default()
                },
            })
            .collect(),
        inverse_bind: Vec::new(),
        root: Mat4::IDENTITY,
    });
    let still = |name: &str| AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: Vec::new(),
        morph_channels: Vec::new(),
    };
    let asset = generate(&skeleton, None, &GenerateOptions::default()).unwrap();
    let mut animator = Animator::new(
        skeleton,
        Arc::new(vec![still("Idle"), still("GetUpFront"), still("GetUpBack")]),
    );
    animator.play("Idle", 0.0, true);
    animator.update(0.0);
    let mut ragdoll = Ragdoll::new(Arc::new(asset));
    ragdoll.network = network;
    world.spawn_bundle((
        Name(name.into()),
        Transform::from_xyz(x, 0.0, 0.0),
        animator,
        ragdoll,
        Replicated::default(),
        SceneId(id),
    ));
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn ragdoll<'w>(game: &'w Simulation, name: &str) -> &'w Ragdoll {
    let world = game.world();
    world.get::<Ragdoll>(find(world, name)).unwrap()
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

/// Knocks a doll over on the server: dynamic, and a shove at the head.
fn knock_over(game: &mut Simulation, name: &str) {
    let world = game.world_mut();
    let entity = find(world, name);
    let ragdoll = world.get_mut::<Ragdoll>(entity).unwrap();
    let head = ragdoll.bone_index("head").unwrap();
    let (point, _) = ragdoll.bone_transform(head).unwrap();
    ragdoll.set_mode(RagdollMode::Dynamic, 0.0);
    ragdoll.apply_impulse(head, Vec3::new(0.0, 0.0, 25.0), point);
}

#[test]
fn cosmetic_ragdolls_follow_the_servers_triggers_and_replicated_ones_its_pose() {
    let dir = assets("fall");
    let hub = LoopbackHub::with_seed(17);
    let mut server = game(&dir);
    let mut client = game(&dir);
    for world in [server.world_mut(), client.world_mut()] {
        doll(world, "Cosmetic", 10, -2.0, RagdollNetwork::Cosmetic);
        doll(world, "Puppet", 11, 2.0, RagdollNetwork::Replicated);
    }
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    step(&mut [&mut server, &mut client], 60);
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );
    for name in ["Cosmetic", "Puppet"] {
        assert!(ragdoll(&server, name).is_built() && ragdoll(&client, name).is_built());
        assert!(
            !ragdoll(&client, name).is_puppet(),
            "standing: no pose sent"
        );
    }

    knock_over(&mut server, "Cosmetic");
    knock_over(&mut server, "Puppet");
    step(&mut [&mut server, &mut client], 240);

    let hips = |game: &Simulation, name: &str| ragdoll(game, name).bone_transform(0).unwrap().0;
    for name in ["Cosmetic", "Puppet"] {
        let fallen = hips(&server, name);
        assert!(fallen.y < 0.5, "{name} fell on the server: {fallen}");
    }
    assert!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .stats
            .ragdoll_commands
            >= 2,
        "the cosmetic doll's mode change and impulse were sent"
    );

    // The cosmetic doll fell on the client by itself, and near the server's.
    let cosmetic = ragdoll(&client, "Cosmetic");
    assert_eq!(cosmetic.mode(), &RagdollMode::Dynamic);
    assert!(!cosmetic.is_puppet());
    let client_hips = hips(&client, "Cosmetic");
    let server_hips = hips(&server, "Cosmetic");
    assert!(client_hips.y < 0.5, "fell on the client: {client_hips}");
    let apart = (client_hips - server_hips).length();
    assert!(apart < 0.6, "landed {apart} m from the server's doll");
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .stats
            .ragdoll_commands
            >= 2
    );

    // The replicated doll shows the server's pose.
    let puppet = ragdoll(&client, "Puppet");
    assert!(puppet.is_puppet());
    let server_puppet = ragdoll(&server, "Puppet");
    for bone in 0..server_puppet.bone_names().count() {
        let (theirs_at, theirs) = server_puppet.bone_transform(bone).unwrap();
        let (mine_at, mine) = puppet.bone_transform(bone).unwrap();
        assert!(
            (mine_at - theirs_at).length() < 0.15,
            "bone {bone} at {mine_at} vs {theirs_at}"
        );
        assert!(
            mine.angle_between(theirs) < 0.3,
            "bone {bone} turned {} rad away",
            mine.angle_between(theirs)
        );
    }

    // A get-up reaches the cosmetic copy; the replicated one lets go of the pose once the
    // server's doll is kinematic again.
    for name in ["Cosmetic", "Puppet"] {
        let world = server.world_mut();
        let entity = find(world, name);
        world.get_mut::<Ragdoll>(entity).unwrap().get_up(0.5);
    }
    step(&mut [&mut server, &mut client], 20);
    assert_eq!(ragdoll(&client, "Cosmetic").mode(), &RagdollMode::Kinematic);
    assert!(ragdoll(&client, "Cosmetic").root_target().is_none());
    step(&mut [&mut server, &mut client], 40);
    assert!(
        !ragdoll(&client, "Puppet").is_puppet(),
        "the pose stopped once the server's doll stood up"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
