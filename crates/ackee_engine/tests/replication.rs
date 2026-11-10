//! The replication registry in the engine: engine encoders (transforms, velocities,
//! character controllers, animators, ragdolls) and gameplay fields flagged `replicated`.

mod support;

use std::path::Path;
use std::sync::Arc;

use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::{AnimationClip, Joint, JointPose, Skeleton};
use ackee_engine::game::{GameAssets, GamePlugin, spawn_scene};
use ackee_engine::net::ReplicationRegistry;
use ackee_engine::physics::{CharacterController, Physics};
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{Ragdoll, RagdollAsset, RagdollMode};
use ackee_engine::reflect::binary::{BitReader, BitWriter};
use ackee_engine::reflect::{PropertyValue, TypeDesc};
use ackee_engine::replication::{build_registry, engine_registry};
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::{EngineComponents, Name};

const SCENE: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 6.0, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some(())),
    (id: Some(3), name: Some("Hero"), character_controller: Some(()), components: [(type: "Inventory", properties: {})]),
])"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn names(registry: &ReplicationRegistry) -> Vec<String> {
    registry
        .components()
        .iter()
        .map(|c| c.name().to_owned())
        .collect()
}

fn load_with_probe() -> World {
    let mut world = World::new();
    world.insert_resource(ScriptHost::new());
    world.insert_resource(EngineComponents::with_scene_components());
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.load_module(world, support::rust_module("probe_rust"))
        })
        .unwrap();
    let scene = SceneFile::parse(SCENE, Path::new("replication.ron")).unwrap();
    spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    world
}

#[test]
fn the_registry_lists_engine_state_and_replicated_gameplay_fields() {
    let mut world = load_with_probe();
    let registry = build_registry(&world);
    // Phase 45b replicates blackboards, Phase 54 gameplay tags and attributes, Phase 87b
    // abilities' activation counts, and Phase 74c an entity's own material parameters. The
    // probe's `Broadcaster` (ABI 1.51's replication groups and dormancy) replicates too.
    assert_eq!(
        names(&registry),
        [
            "AnimationGraph",
            "Animator",
            "Blackboard",
            "CharacterController",
            "Face",
            "GameplayAbilities",
            "GameplayAttributes",
            "GameplayTags",
            "MaterialParameters",
            "Ragdoll",
            "Transform",
            "Velocity",
            "probe_rust.Broadcaster",
            "probe_rust.Inventory",
            "probe_rust.Netter"
        ]
    );
    // A graph sends its parameters and which graph is playing; no pose ever crosses the wire,
    // because a client evaluates its own.
    let graph = registry.index_of("AnimationGraph").unwrap();
    let fields: Vec<&str> = registry
        .component(graph)
        .unwrap()
        .fields()
        .iter()
        .map(|field| field.name.as_str())
        .collect();
    assert_eq!(fields, ["bools", "floats", "graph", "ints"]);
    // A face is the fifty-two weights, at six bits each.
    let face = registry.index_of("Face").unwrap();
    let weights = &registry.component(face).unwrap().fields()[0];
    assert_eq!(weights.name, "weights");
    assert_eq!(weights.meta.quantization.map(|q| q.bits), Some(6));
    let inventory = registry.index_of("probe_rust.Inventory").unwrap();
    let component = registry.component(inventory).unwrap();
    let fields: Vec<&str> = component.fields().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(fields, ["mood"], "only the field flagged replicated");
    assert_eq!(component.notify(0), Some("on_mood"));
    assert!(matches!(component.fields()[0].ty, TypeDesc::Enum(_)));

    assert_eq!(build_registry(&world).schema_hash(), registry.schema_hash());
    assert_ne!(engine_registry().schema_hash(), registry.schema_hash());

    // Without a physics resource nothing has a velocity.
    let hero = find(&world, "Hero");
    let controller = registry.index_of("CharacterController").unwrap();
    let transform = registry.index_of("Transform").unwrap();
    assert_eq!(
        registry.components_on(&world, hero),
        vec![controller, transform, inventory]
    );
    assert_eq!(
        registry.read(&world, hero, inventory),
        Some(vec![PropertyValue::Enum(0)])
    );
    registry
        .write(&mut world, hero, inventory, 0, &PropertyValue::Enum(3))
        .unwrap();
    assert_eq!(
        registry.read(&world, hero, inventory),
        Some(vec![PropertyValue::Enum(3)])
    );
    assert!(
        registry
            .write(&mut world, hero, inventory, 0, &PropertyValue::Enum(1))
            .is_err(),
        "Mood has no variant 1"
    );
    let floor = find(&world, "Floor");
    assert_eq!(registry.read(&world, floor, inventory), None);
    assert!(
        registry
            .write(&mut world, floor, inventory, 0, &PropertyValue::Enum(3))
            .is_err()
    );
}

#[test]
fn transforms_round_trip_within_a_millimetre() {
    let registry = engine_registry();
    let mut world = World::new();
    let entity = world.spawn();
    let original = Transform {
        translation: Vec3::new(123.4567, -0.0005, 2000.25),
        rotation: Quat::from_euler(ackee_engine::core::math::EulerRot::YXZ, 1.1, -0.4, 0.25),
        scale: Vec3::new(1.5, 1.0, 1.0),
    };
    let _ = world.insert(entity, original);
    let transform = registry.index_of("Transform").unwrap();
    let component = registry.component(transform).unwrap();
    let fields: Vec<&str> = component.fields().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(fields, ["rotation", "scale", "teleport", "translation"]);

    let values = registry.read(&world, entity, transform).unwrap();
    let mut writer = BitWriter::new();
    for (i, value) in values.iter().enumerate() {
        registry
            .encode_field(&world, &mut writer, transform, i, value)
            .unwrap();
    }
    let bytes = writer.finish();
    assert!(bytes.len() <= 20, "{} bytes for a transform", bytes.len());

    let mut reader = BitReader::new(&bytes);
    let mut decoded = Vec::new();
    for i in 0..4 {
        decoded.push(
            registry
                .decode_field(&world, &mut reader, transform, i)
                .unwrap(),
        );
    }
    let (
        PropertyValue::Quat(q),
        PropertyValue::Vec3(s),
        PropertyValue::Bool(false),
        PropertyValue::Vec3(t),
    ) = (&decoded[0], &decoded[1], &decoded[2], &decoded[3])
    else {
        panic!("{decoded:?}");
    };
    let t = Vec3::from_array(*t);
    assert!(
        (t - original.translation).abs().max_element() <= 0.001,
        "{t}"
    );
    let q = Quat::from_array(*q);
    assert!(q.dot(original.rotation).abs() > 0.9999, "{q}");
    let s = Vec3::from_array(*s);
    assert!((s - original.scale).abs().max_element() <= 0.02, "{s}");

    // Writing the decoded values back moves the entity.
    let other = world.spawn();
    let _ = world.insert(other, Transform::default());
    for (i, value) in decoded.iter().enumerate() {
        registry
            .write(&mut world, other, transform, i, value)
            .unwrap();
    }
    let moved = world.get::<Transform>(other).unwrap();
    assert!(
        (moved.translation - original.translation)
            .abs()
            .max_element()
            <= 0.001
    );
    assert!(moved.rotation.dot(original.rotation).abs() > 0.9999);
}

#[test]
fn velocities_and_controllers_replicate_from_a_running_game() {
    let dir = std::env::temp_dir().join(format!("ackee_replication_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("level.ron");
    std::fs::write(&scene, SCENE).unwrap();
    let mut app = App::new();
    app.load_module(support::rust_module("probe_rust")).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: scene.clone(),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut world = app.run_simulation(5).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let registry = world
        .remove_resource::<ReplicationRegistry>()
        .expect("the game plugin builds the registry");
    assert_eq!(registry.len(), 15, "{:?}", names(&registry));

    let crate_ = find(&world, "Crate");
    let velocity = registry.index_of("Velocity").unwrap();
    assert!(registry.has(&world, crate_, velocity));
    assert!(
        !registry.has(&world, find(&world, "Floor"), velocity),
        "no body, no velocity"
    );
    let values = registry.read(&world, crate_, velocity).unwrap();
    let PropertyValue::Vec3(linear) = values[1] else {
        panic!("{values:?}");
    };
    assert!(linear[1] < 0.0, "falling: {linear:?}");
    registry
        .write(
            &mut world,
            crate_,
            velocity,
            1,
            &PropertyValue::Vec3([0.0, 5.0, 0.0]),
        )
        .unwrap();
    let physics = world.resource::<Physics>().unwrap();
    assert_eq!(
        physics.linear_velocity(crate_),
        Some(Vec3::new(0.0, 5.0, 0.0))
    );

    let hero = find(&world, "Hero");
    let controller = registry.index_of("CharacterController").unwrap();
    assert_eq!(
        registry.read(&world, hero, controller),
        Some(vec![PropertyValue::Bool(false)])
    );
    registry
        .write(&mut world, hero, controller, 0, &PropertyValue::Bool(true))
        .unwrap();
    assert!(world.get::<CharacterController>(hero).unwrap().grounded);
}

fn animator() -> Animator {
    let skeleton = Arc::new(Skeleton {
        joints: vec![Joint {
            name: "root".into(),
            parent: None,
            rest: JointPose::default(),
        }],
        inverse_bind: vec![Mat4::IDENTITY],
        root: Mat4::IDENTITY,
    });
    let clips = Arc::new(vec![
        AnimationClip {
            name: "Idle".into(),
            duration: 1.0,
            channels: Vec::new(),
            morph_channels: Vec::new(),
        },
        AnimationClip {
            name: "Run".into(),
            duration: 2.0,
            channels: Vec::new(),
            morph_channels: Vec::new(),
        },
    ]);
    Animator::new(skeleton, clips)
}

#[test]
fn animators_replicate_their_playback() {
    let registry = engine_registry();
    let mut world = World::new();
    let entity = world.spawn();
    let mut animator = animator();
    animator.play("Idle", 0.0, false);
    animator.play("Run", 0.5, true);
    animator.advance(0.2);
    let _ = world.insert(entity, animator);

    let index = registry.index_of("Animator").unwrap();
    let fields: Vec<&str> = registry
        .component(index)
        .unwrap()
        .fields()
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(
        fields,
        ["clip", "fade", "looping", "playing", "speed", "time"]
    );
    let values = registry.read(&world, entity, index).unwrap();
    assert_eq!(values[0], PropertyValue::String("Run".into()));
    let PropertyValue::F32(fade) = values[1] else {
        panic!("{values:?}");
    };
    assert!(
        (fade - 0.3).abs() < 0.001,
        "seconds of cross-fade left: {fade}"
    );
    assert_eq!(values[2], PropertyValue::Bool(true));
    assert_eq!(values[3], PropertyValue::Bool(true));
    assert_eq!(values[4], PropertyValue::F32(1.0));
    assert_eq!(values[5], PropertyValue::F32(0.2));

    // Quantized on the wire, close enough on arrival.
    let mut writer = BitWriter::new();
    for (i, value) in values.iter().enumerate() {
        registry
            .encode_field(&world, &mut writer, index, i, value)
            .unwrap();
    }
    let bytes = writer.finish();
    let mut reader = BitReader::new(&bytes);
    let clip = registry
        .decode_field(&world, &mut reader, index, 0)
        .unwrap();
    assert_eq!(clip, PropertyValue::String("Run".into()));
    let PropertyValue::F32(fade) = registry
        .decode_field(&world, &mut reader, index, 1)
        .unwrap()
    else {
        panic!();
    };
    assert!((fade - 0.3).abs() < 0.01, "{fade}");

    registry
        .write(
            &mut world,
            entity,
            index,
            0,
            &PropertyValue::String("Idle".into()),
        )
        .unwrap();
    registry
        .write(&mut world, entity, index, 5, &PropertyValue::F32(0.7))
        .unwrap();
    registry
        .write(&mut world, entity, index, 2, &PropertyValue::Bool(false))
        .unwrap();
    registry
        .write(&mut world, entity, index, 3, &PropertyValue::Bool(false))
        .unwrap();
    let animator = world.get::<Animator>(entity).unwrap();
    assert_eq!(animator.current(), Some("Idle"));
    assert_eq!(animator.time(), 0.7);
    assert!(!animator.looping());
    assert!(!animator.playing);
    assert!(
        registry
            .write(
                &mut world,
                entity,
                index,
                0,
                &PropertyValue::String("Fly".into())
            )
            .is_err(),
        "an unknown clip is refused"
    );
}

#[test]
fn ragdoll_modes_replicate() {
    let registry = engine_registry();
    let mut world = World::new();
    let entity = world.spawn();
    let mut ragdoll = Ragdoll::new(Arc::new(RagdollAsset::default()));
    ragdoll.set_mode(RagdollMode::Dynamic, 0.0);
    let _ = world.insert(entity, ragdoll);

    let index = registry.index_of("Ragdoll").unwrap();
    let values = registry.read(&world, entity, index).unwrap();
    assert_eq!(values[1], PropertyValue::I32(1));
    assert_eq!(
        values[2],
        PropertyValue::Array(Vec::new()),
        "no pose captured"
    );
    assert_eq!(values[3], PropertyValue::Vec3([0.0; 3]));
    assert_eq!(values[4], PropertyValue::String(String::new()));

    registry
        .write(&mut world, entity, index, 1, &PropertyValue::I32(3))
        .unwrap();
    registry
        .write(
            &mut world,
            entity,
            index,
            4,
            &PropertyValue::String("spine".into()),
        )
        .unwrap();
    assert_eq!(
        world.get::<Ragdoll>(entity).unwrap().mode(),
        &RagdollMode::Partial {
            root_bone: "spine".into()
        }
    );
    registry
        .write(&mut world, entity, index, 1, &PropertyValue::I32(0))
        .unwrap();
    assert_eq!(
        world.get::<Ragdoll>(entity).unwrap().mode(),
        &RagdollMode::Kinematic
    );
    assert!(
        registry
            .write(&mut world, entity, index, 1, &PropertyValue::I32(9))
            .is_err()
    );
}

/// Phase 74c, ABI 1.51: an entity's own material parameters replicate as one block, through the
/// wire's encoding, and a client's copy draws the server's values; a cleared entity sends an
/// empty block.
#[test]
fn material_parameters_replicate_as_one_block() {
    use ackee_engine::materials::EntityParameters;
    let registry = engine_registry();
    let index = registry.index_of("MaterialParameters").unwrap();
    let mut server = World::new();
    let entity = server.spawn();
    assert!(registry.read(&server, entity, index).is_none());
    let mut parameters = EntityParameters::default();
    parameters.set("Glow", [9.0, 2.6, 0.45, 1.0]);
    parameters.set("Fade", [0.25, 0.0, 0.0, 0.0]);
    let _ = server.insert(entity, parameters.clone());
    let values = registry.read(&server, entity, index).unwrap();
    let mut writer = BitWriter::new();
    registry
        .encode_field(&server, &mut writer, index, 0, &values[0])
        .unwrap();
    let bytes = writer.finish();
    let mut reader = BitReader::new(&bytes);
    let decoded = registry
        .decode_field(&server, &mut reader, index, 0)
        .unwrap();
    let mut client = World::new();
    let copy = client.spawn();
    registry
        .write(&mut client, copy, index, 0, &decoded)
        .unwrap();
    assert_eq!(client.get::<EntityParameters>(copy), Some(&parameters));

    // Cleared: an empty block, which empties the client's.
    server
        .get_mut::<EntityParameters>(entity)
        .unwrap()
        .values
        .clear();
    let values = registry.read(&server, entity, index).unwrap();
    registry
        .write(&mut client, copy, index, 0, &values[0])
        .unwrap();
    assert!(
        client
            .get::<EntityParameters>(copy)
            .unwrap()
            .values
            .is_empty()
    );
    // A block that does not decode is refused.
    let broken = PropertyValue::Array(vec![PropertyValue::I32(5)]);
    assert!(
        registry
            .write(&mut client, copy, index, 0, &broken)
            .is_err()
    );
}
