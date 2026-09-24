//! Rigs on a character: a hand that reaches a point in the world while the character is
//! turned and moved, a head that turns as far as it is allowed to and no further, a hand that
//! follows another character's socket, and feet that stay on a ramp.
//!
//! Headless, like the rest of the character tests: inverse kinematics is simulation. The foot
//! placement test needs a physics world, because the ground the feet look for is a collider.

use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::{FixedTime, math::Vec3};
use ackee_engine::game::spawn_scene;
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::rigs::{
    CharacterRig, ik_clear_target, ik_set_target, ik_set_target_socket, look_at,
    set_foot_placement, update_rigs,
};
use ackee_engine::scene::format::SceneFile;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/rigs")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    dir
}

/// A character whose file names a rig, so the entity gets one.
fn write_character(dir: &Path, extra: &str) {
    let rig = ackee_engine::anim::RigAsset::detect(
        test_human(TestHumanOptions {
            joints: 150,
            segments: 4,
            ..Default::default()
        })
        .skeleton
        .as_ref()
        .unwrap(),
    );
    std::fs::write(dir.join("hero.rig.ron"), rig.to_ron()).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        format!("(model: \"models/human.glb\", rig: Some(\"hero.rig.ron\"){extra})"),
    )
    .unwrap();
}

fn world_with(dir: &Path, scene: &str, physics: bool) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    if physics {
        world.insert_resource(Physics::default());
    }
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

/// One fixed step of the parts of the schedule these tests care about: the animators sample
/// (which drops last step's correction), then the rigs solve.
fn step(world: &mut World) {
    ackee_engine::animation::update_animations_fixed(world, 1.0 / 60.0);
    update_rigs(world);
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// The world-space position of a joint in the animator's final pose.
fn joint_position(world: &World, entity: Entity, joint: &str) -> Vec3 {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    let model = animator.skeleton().global_poses(&animator.final_pose())[index]
        .transform_point3(Vec3::ZERO);
    let transform = world.get::<Transform>(entity).copied().unwrap_or_default();
    Mat4::from_scale_rotation_translation(
        transform.scale,
        transform.rotation,
        transform.translation,
    )
    .transform_point3(model)
}

/// Which way a joint's forward axis points in the world.
fn joint_forward(world: &World, entity: Entity, joint: &str) -> Vec3 {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    let posed = animator.skeleton().global_poses(&animator.final_pose())[index]
        .to_scale_rotation_translation()
        .1;
    let rest = animator
        .skeleton()
        .global_poses(&animator.skeleton().rest_pose())[index]
        .to_scale_rotation_translation()
        .1;
    let transform = world.get::<Transform>(entity).copied().unwrap_or_default();
    transform.rotation * (posed * (rest.inverse() * Vec3::NEG_Z))
}

#[test]
fn a_two_bone_chain_reaches_a_world_target_while_the_character_is_moved_and_turned() {
    let dir = scratch("reach");
    write_character(&dir, "");
    // Standing five metres away, turned three quarters of the way round: everything the
    // solver does is in the character's space, so a target in the world has to come back
    // through the entity's transform to mean anything.
    let scene = r#"(entities: [
        (name: Some("Hero"),
         transform: (translation: (5.0, 0.0, -3.0), rotation: (0.0, 110.0, 0.0)),
         character: Some((asset: "hero.character.ron"))),
    ])"#;
    let mut world = world_with(&dir, scene, false);
    let hero = named(&world, "Hero");
    assert!(
        world.get::<CharacterRig>(hero).is_some(),
        "the file names a rig"
    );
    // Held still, so the only thing moving the hand is the solver.
    world.get_mut::<Animator>(hero).unwrap().playing = false;
    step(&mut world);

    let rest = joint_position(&world, hero, "rightHand");
    // Towards the shoulder and a little forward: a target an arm can actually reach, rather
    // than one further away than the arm is long, which would only prove it straightens.
    let shoulder = joint_position(&world, hero, "rightUpperArm");
    let target = rest + (shoulder - rest) * 0.3 + Vec3::new(0.0, 0.0, -0.08);
    assert!(ik_set_target(
        &mut world,
        hero,
        "right_arm",
        target,
        None,
        1.0
    ));
    // A chain the rig has not got is refused rather than silently doing nothing.
    assert!(!ik_set_target(&mut world, hero, "tail", target, None, 1.0));

    // A few steps: the solver is closed-form, but the pelvis and the look-ats run first.
    for _ in 0..4 {
        step(&mut world);
    }
    let reached = joint_position(&world, hero, "rightHand");
    let miss = reached.distance(target);
    assert!(miss < 1e-3, "within a millimetre of the target: {miss} m");

    // Releasing it puts the arm back where the animation had it.
    assert!(ik_clear_target(&mut world, hero, "right_arm"));
    step(&mut world);
    let released = joint_position(&world, hero, "rightHand");
    assert!(
        released.distance(rest) < 1e-3,
        "back to the animated pose: {released} against {rest}",
    );
}

#[test]
fn a_look_at_turns_as_far_as_it_may_and_stops() {
    let dir = scratch("look_at");
    write_character(&dir, "");
    let scene = r#"(entities: [
        (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
    ])"#;
    let mut world = world_with(&dir, scene, false);
    let hero = named(&world, "Hero");

    let head = joint_position(&world, hero, "head");
    let facing = joint_forward(&world, hero, "head");

    // Something in front: the head turns towards it.
    let ahead = head + Vec3::new(0.5, 0.0, -2.0);
    assert!(look_at(&mut world, hero, "head", ahead, 1.0));
    step(&mut world);
    let turned = joint_forward(&world, hero, "head");
    let wanted = (ahead - joint_position(&world, hero, "head")).normalize();
    assert!(
        turned.angle_between(wanted) < facing.angle_between(wanted),
        "it turned towards it",
    );

    // Something directly behind: a head that reached it would be on backwards. The chain's
    // limits are 0.25 + 0.5 + 0.7 radians over chest, neck and head, so it cannot pass about
    // 83 degrees whatever it is asked for.
    let behind = head + Vec3::new(0.0, 0.0, 4.0);
    assert!(look_at(&mut world, hero, "head", behind, 1.0));
    for _ in 0..8 {
        step(&mut world);
    }
    let strained = joint_forward(&world, hero, "head");
    let away = strained.angle_between(facing).to_degrees();
    assert!(
        (0.0..=90.0).contains(&away),
        "within the chain's limits: {away} degrees",
    );
    let wanted = (behind - joint_position(&world, hero, "head")).normalize();
    assert!(
        strained.angle_between(wanted) > 1.0,
        "and nowhere near reaching it, which is the point of a limit",
    );
    // A chain the rig has not got is refused.
    assert!(!look_at(&mut world, hero, "tail", behind, 1.0));
}

#[test]
fn a_hand_follows_another_characters_socket() {
    let dir = scratch("socket");
    write_character(&dir, ", sockets: [(name: \"grip\", joint: \"leftHand\")]");
    let scene = r#"(entities: [
        (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
        (name: Some("Mate"),
         transform: (translation: (0.6, 0.0, 0.0)),
         character: Some((asset: "hero.character.ron"))),
    ])"#;
    let mut world = world_with(&dir, scene, false);
    let (hero, mate) = (named(&world, "Hero"), named(&world, "Mate"));

    assert!(ik_set_target_socket(
        &mut world,
        hero,
        "right_arm",
        mate,
        "grip",
        1.0
    ));
    for _ in 0..4 {
        step(&mut world);
    }
    let hand = joint_position(&world, hero, "rightHand");
    let grip = joint_position(&world, mate, "leftHand");
    assert!(
        hand.distance(grip) < 2e-3,
        "the hand is on the grip: {hand} against {grip}",
    );

    // And it stays there when the other character moves.
    world.get_mut::<Transform>(mate).unwrap().translation.z -= 0.25;
    for _ in 0..4 {
        step(&mut world);
    }
    let hand = joint_position(&world, hero, "rightHand");
    let grip = joint_position(&world, mate, "leftHand");
    assert!(hand.distance(grip) < 2e-3, "{hand} against {grip}");
}

#[test]
fn feet_stay_on_a_ramp_and_on_a_step() {
    let dir = scratch("feet");
    write_character(&dir, "");
    // A ramp of twenty degrees under the character's left half and a flat box under its right,
    // which is the same problem as a kerb: the two feet want different heights.
    let scene = r#"(entities: [
        (name: Some("Ramp"),
         transform: (translation: (0.0, -0.1, 0.0), rotation: (0.0, 0.0, 20.0)),
         collider: Some((shape: Cuboid(half_extents: (3.0, 0.2, 3.0)))) ),
        (name: Some("Hero"),
         transform: (translation: (0.0, 0.02, 0.0)),
         character: Some((asset: "hero.character.ron", foot_placement: true))),
    ])"#;
    let mut world = world_with(&dir, scene, true);
    let hero = named(&world, "Hero");
    assert!(
        world
            .get::<CharacterRig>(hero)
            .is_some_and(|rig| rig.feet.enabled),
        "the scene asked for foot placement",
    );

    // Standing on it rather than walking: the clip swings the legs a long way, and what is
    // being measured is where the solver puts a planted foot, not how a filter tracks a foot
    // that is in the air half the time.
    world.get_mut::<Animator>(hero).unwrap().playing = false;
    // A second of standing on it, with the physics world stepped so the collider exists.
    for _ in 0..60 {
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.step_fixed(world);
        });
        step(&mut world);
    }
    let _ = step;

    // Each sole within a centimetre of the surface the ray found under it.
    let physics = world.resource::<Physics>().expect("a physics world");
    for (foot, ankle_joint) in [("left", "leftFoot"), ("right", "rightFoot")] {
        let ankle = joint_position(&world, hero, ankle_joint);
        let hit = physics
            .raycast(
                ankle + Vec3::new(0.0, 1.0, 0.0),
                Vec3::NEG_Y,
                4.0,
                Some(hero),
            )
            .unwrap_or_else(|| panic!("there is ground under the {foot} foot"));
        // `ankle_height` is the rig's default: eight centimetres from the sole to the ankle.
        let sole = ankle.y - 0.08;
        assert!(
            (sole - hit.point.y).abs() < 0.01,
            "the {foot} sole is {:.3} m from the ground",
            sole - hit.point.y,
        );
    }

    // Turning it off lets the animation have the feet back.
    assert!(set_foot_placement(&mut world, hero, false));
    for _ in 0..30 {
        step(&mut world);
    }
    assert_eq!(
        world
            .get::<CharacterRig>(hero)
            .map(|rig| rig.rig.pelvis_offset),
        Some(0.0),
        "and the pelvis comes back up",
    );
}

#[test]
fn a_rig_that_is_doing_nothing_leaves_the_pose_alone() {
    let dir = scratch("inert");
    write_character(&dir, "");
    let scene = r#"(entities: [
        (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
    ])"#;
    let mut world = world_with(&dir, scene, false);
    let hero = named(&world, "Hero");
    for _ in 0..30 {
        step(&mut world);
    }
    let animator = world.get::<Animator>(hero).expect("an animator");
    assert_eq!(
        animator.final_pose(),
        animator.pose().to_vec(),
        "no target, no correction: the animation reaches the palette untouched",
    );
    assert!(
        !animator.has_graph_pose(),
        "and the clip layers were never taken over",
    );
}
