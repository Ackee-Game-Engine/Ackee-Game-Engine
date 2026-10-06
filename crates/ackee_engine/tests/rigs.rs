//! Rigs on a character: a hand that reaches a point in the world while the character is
//! turned and moved, a head that turns as far as it is allowed to and no further, a hand that
//! follows another character's socket, and feet that stay on a ramp.
//!
//! Headless, like the rest of the character tests: inverse kinematics is simulation. The foot
//! placement test needs a physics world, because the ground the feet look for is a collider.

use std::path::{Path, PathBuf};

use ackee_engine::anim::RigAsset;
use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::math::Quat;
use ackee_engine::core::{FixedTime, math::Vec3};
use ackee_engine::game::spawn_scene;
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::rigs::{
    CharacterRig, FOOT_FEATURES, FOOT_LOCK, FOOT_STRIDE_WARP, FOOT_TOE_ROLL, foot_features,
    foot_report, ik_clear_target, ik_set_target, ik_set_target_socket, look_at, set_foot_features,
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

// ----- Phase 35a: feet that stay put -----------------------------------------------------

/// A character whose rig file is the detected one changed by `edit`.
fn write_character_with(dir: &Path, extra: &str, edit: impl Fn(&mut RigAsset)) {
    let mut rig = RigAsset::detect(
        test_human(TestHumanOptions {
            joints: 150,
            segments: 4,
            ..Default::default()
        })
        .skeleton
        .as_ref()
        .unwrap(),
    );
    edit(&mut rig);
    std::fs::write(dir.join("hero.rig.ron"), rig.to_ron()).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        format!("(model: \"models/human.glb\", rig: Some(\"hero.rig.ron\"){extra})"),
    )
    .unwrap();
}

/// Stands the figure in its rest pose, both feet flat under its hips: the `Talk` clip moves no
/// joints. (The figure's `Walk`, held, would leave its legs thirty degrees apart.)
fn stand(world: &mut World, hero: Entity) {
    let animator = world.get_mut::<Animator>(hero).unwrap();
    assert!(animator.play("Talk", 0.0, true));
    animator.playing = false;
}

/// One fixed step with the physics world stepped first, so the colliders the feet look for
/// exist and stay where they are.
fn physics_step(world: &mut World) {
    world.resource_scope::<Physics, _>(|world, physics| {
        physics.step_fixed(world);
    });
    step(world);
}

/// Turns the character on the spot by `degrees` a step for `steps` steps after a second of
/// standing, and returns each step's world position of both ankles and whether each was pinned.
/// `max_distance` is the lock's own.
fn turning_replay(
    lock: bool,
    max_distance: f32,
    steps: usize,
    degrees: f32,
) -> Vec<[(Vec3, bool); 2]> {
    let dir = scratch(&format!(
        "turn_{lock}_{}_{steps}_{}",
        (max_distance * 100.0) as u32,
        (degrees * 100.0) as u32
    ));
    write_character_with(&dir, "", |rig| {
        for foot in &mut rig.feet {
            foot.lock.enabled = lock;
            foot.lock.max_distance = max_distance;
        }
    });
    // Flat ground ten centimetres above the soles, so both knees bend a little and a leg has
    // the slack to twist under a turning body.
    let scene = r#"(entities: [
        (name: Some("Ground"),
         transform: (translation: (0.0, -0.1, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (3.0, 0.2, 3.0)))) ),
        (name: Some("Hero"), character: Some((asset: "hero.character.ron", foot_placement: true))),
    ])"#;
    let mut world = world_with(&dir, scene, true);
    let hero = named(&world, "Hero");
    stand(&mut world, hero);
    for _ in 0..60 {
        physics_step(&mut world);
    }
    let mut out = Vec::with_capacity(steps);
    for _ in 0..steps {
        let transform = world.get_mut::<Transform>(hero).unwrap();
        transform.rotation =
            (Quat::from_rotation_y(degrees.to_radians()) * transform.rotation).normalize();
        physics_step(&mut world);
        let sample = |foot: &str, joint: &str| {
            let locked = foot_report(&world, hero, foot).is_some_and(|report| report.locked);
            (joint_position(&world, hero, joint), locked)
        };
        out.push([
            sample("left_leg", "leftFoot"),
            sample("right_leg", "rightFoot"),
        ]);
    }
    out
}

#[test]
fn a_locked_foot_stays_put_while_the_character_turns_on_the_spot() {
    // Forty steps of 0.75 degrees: thirty degrees in two thirds of a second.
    let locked = turning_replay(true, 0.3, 40, 0.75);
    for (side, name) in ["left", "right"].iter().enumerate() {
        assert!(
            locked.iter().all(|step| step[side].1),
            "the {name} foot planted while standing and stayed pinned through the turn",
        );
        let start = locked[0][side].0;
        let moved = locked
            .iter()
            .map(|step| step[side].0.distance(start))
            .fold(0.0f32, f32::max);
        println!("{name} foot, pinned: moved {:.4} mm", moved * 1000.0);
        assert!(moved < 1e-3, "the {name} foot moved {moved} m while pinned");
    }
    // Without the lock the feet turn with the body: thirty degrees about the middle, 4.7 cm
    // for an ankle nine centimetres to the side.
    let free = turning_replay(false, 0.3, 40, 0.75);
    for (side, name) in ["left", "right"].iter().enumerate() {
        assert!(free.iter().all(|step| !step[side].1));
        let moved = free[39][side].0.distance(free[0][side].0);
        println!("{name} foot, free: moved {:.1} mm", moved * 1000.0);
        assert!(
            moved > 0.03,
            "the {name} foot turned with the body: {moved} m"
        );
    }
    // A replay repeats to the bit.
    assert_eq!(turning_replay(true, 0.3, 40, 0.75), locked);
}

#[test]
fn a_pinned_foot_lets_go_when_the_turn_goes_past_its_reach() {
    // Two degrees a step for sixty steps: a hundred and twenty degrees, past what a leg
    // twists. With `max_distance` at 8 cm the pinned point falls that far behind the animated
    // foot at about 53 degrees, and the foot lets go, blends back and plants again.
    let replay = turning_replay(true, 0.08, 60, 2.0);
    let let_go = replay
        .iter()
        .position(|step| !step[0].1)
        .expect("the left foot let go");
    assert!(let_go > 20, "not before it had to: step {let_go}");
    assert!(
        replay[let_go..].iter().any(|step| step[0].1),
        "and planted again"
    );
    // Nothing jumps: the blend back is continuous.
    for pair in replay.windows(2) {
        let jump = pair[1][0].0.distance(pair[0][0].0);
        assert!(jump < 0.05, "the left ankle jumped {jump} m in a step");
    }
}

/// A step under the front of the feet: the heels on ground at y = 0.1 and the balls over a
/// drop of `drop` metres just in front of them.
fn standing_at_a_step(name: &str, drop: f32, roll: bool) -> (World, Entity) {
    let dir = scratch(name);
    write_character_with(&dir, "", |rig| {
        for foot in &mut rig.feet {
            foot.toe_roll.enabled = roll;
            foot.toe_roll.max_angle = 0.5;
        }
    });
    // The figure faces -Z; its ankles are at z = 0 and the balls of its feet 12 cm in front.
    // The edge is at z = -0.06, between them.
    let scene = format!(
        r#"(entities: [
        (name: Some("Upper"),
         transform: (translation: (0.0, -0.1, 1.47)),
         collider: Some((shape: Cuboid(half_extents: (3.0, 0.2, 1.53)))) ),
        (name: Some("Lower"),
         transform: (translation: (0.0, {lower}, -1.53)),
         collider: Some((shape: Cuboid(half_extents: (3.0, 0.2, 1.47)))) ),
        (name: Some("Hero"), character: Some((asset: "hero.character.ron", foot_placement: true))),
    ])"#,
        lower = -0.1 - drop,
    );
    let mut world = world_with(&dir, &scene, true);
    let hero = named(&world, "Hero");
    stand(&mut world, hero);
    for _ in 0..60 {
        physics_step(&mut world);
    }
    (world, hero)
}

/// How far the ankle-to-toes rotation is from the rest pose's: the toes' bend.
fn toe_bend(world: &World, entity: Entity, ankle: &str, toes: &str) -> f32 {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let (a, t) = (
        animator.joint_index(ankle).unwrap(),
        animator.joint_index(toes).unwrap(),
    );
    let posed = animator.skeleton().global_poses(&animator.final_pose());
    let rest = animator
        .skeleton()
        .global_poses(&animator.skeleton().rest_pose());
    let rotation = |m: &Mat4| m.to_scale_rotation_translation().1;
    (rotation(&posed[a]).inverse() * rotation(&posed[t]))
        .angle_between(rotation(&rest[a]).inverse() * rotation(&rest[t]))
}

#[test]
fn a_toe_rolls_off_a_step_and_stays_within_its_limit() {
    // Three centimetres down: the foot rolls until the ball is on the lower ground.
    let (world, hero) = standing_at_a_step("toe_small", 0.03, true);
    for (foot, ankle, toes) in [
        ("left_leg", "leftFoot", "leftToes"),
        ("right_leg", "rightFoot", "rightToes"),
    ] {
        let report = foot_report(&world, hero, foot).unwrap();
        assert!(
            report.toe_roll > 0.05 && report.toe_roll < 0.5,
            "{foot} rolled {}",
            report.toe_roll
        );
        // The ball sits 3 cm over its sole (the figure's, with an 8 cm ankle).
        let ball = joint_position(&world, hero, toes);
        let sole = ball.y - 0.03;
        println!(
            "{foot}: rolled {:.3} rad, ball sole {:.2} mm from the lower ground",
            report.toe_roll,
            (sole - 0.07) * 1000.0
        );
        assert!(
            (sole - 0.07).abs() < 2e-3,
            "{foot}: the ball is on the lower ground: {sole}"
        );
        // The heel is still on the upper ground.
        let heel = joint_position(&world, hero, ankle).y - 0.08;
        assert!((heel - 0.1).abs() < 0.01, "{foot}: heel at {heel}");
        assert!(toe_bend(&world, hero, ankle, toes) <= 0.5 + 1e-3);
    }

    // Twenty-five centimetres: a foot cannot reach that, so it stops at its limit.
    let (world, hero) = standing_at_a_step("toe_big", 0.25, true);
    for (foot, ankle, toes) in [
        ("left_leg", "leftFoot", "leftToes"),
        ("right_leg", "rightFoot", "rightToes"),
    ] {
        let roll = foot_report(&world, hero, foot).unwrap().toe_roll;
        let bend = toe_bend(&world, hero, ankle, toes);
        println!("{foot}: rolled {roll:.4} rad, toes bent {bend:.4} rad, limit 0.5");
        assert!(roll <= 0.5 && roll > 0.49, "{foot}: at its limit: {roll}");
        assert!(
            bend <= 0.5 + 1e-3 && bend > 0.48,
            "{foot}: toes bent {bend}"
        );
    }

    // Off, the foot stays flat over the drop.
    let (world, hero) = standing_at_a_step("toe_off", 0.25, false);
    assert_eq!(foot_report(&world, hero, "left_leg").unwrap().toe_roll, 0.0);
    assert!(toe_bend(&world, hero, "leftFoot", "leftToes") < 1e-4);
}

// ----- Stride warping --------------------------------------------------------------------

/// The walk's speed, metres a second, and how far a foot is in front of the hips when it lands.
const WALK_SPEED: f32 = 0.8;
const HALF_STRIDE: f32 = 0.2;
/// The hips' height through the walk: low enough that a leg bends at every point of a stride
/// half as long again.
const HIP_HEIGHT: f32 = 0.88;

/// A walk with root motion: the hips travel at [`WALK_SPEED`] along -Z, each foot is planted for
/// half the second (left first) and moves back under the body at the hips' speed, so that it
/// stands still in the clip's world, and swings forward 12 cm off the ground for the other half.
/// Both legs are solved for every key, so the planted ankle is where the clip says.
fn walk(skeleton: &Skeleton) -> AnimationClip {
    let joint = |name: &str| skeleton.joint_index(name).expect("a joint of the figure");
    let keys = 120;
    let times: Vec<f32> = (0..=keys).map(|k| k as f32 / keys as f32).collect();
    // Where an ankle is relative to the hips at time `t` for a leg planted from `start`.
    let ankle = |t: f32, start: f32| {
        let phase = (t - start).rem_euclid(1.0);
        if phase <= 0.5 {
            (-HALF_STRIDE + WALK_SPEED * phase, 0.06)
        } else {
            let s = (phase - 0.5) / 0.5;
            (
                HALF_STRIDE - 2.0 * HALF_STRIDE * s,
                0.06 + 0.12 * (std::f32::consts::PI * s).sin(),
            )
        }
    };
    // Hip and knee angles about X that put the ankle at (z, y): the thigh's joint is 5 cm under
    // the hips, and each bone of the leg is 0.42 m.
    let solve = |(z, y): (f32, f32)| {
        let drop = HIP_HEIGHT - 0.05 - y;
        let reach = (drop * drop + z * z).sqrt();
        let line = (-z).atan2(drop);
        let half = (reach / 0.84).clamp(-1.0, 1.0).acos();
        (line + half, -2.0 * half)
    };
    let mut channels = Vec::new();
    for (side, start) in [("left", 0.0), ("right", 0.5)] {
        let angles: Vec<(f32, f32)> = times.iter().map(|&t| solve(ankle(t, start))).collect();
        for (part, pick) in [("UpperLeg", 0usize), ("LowerLeg", 1usize)] {
            channels.push(Channel {
                joint: joint(&format!("{side}{part}")),
                times: times.clone(),
                values: Keyframes::Rotation(
                    angles
                        .iter()
                        .map(|a| Quat::from_rotation_x(if pick == 0 { a.0 } else { a.1 }))
                        .collect(),
                ),
                step: false,
            });
        }
    }
    channels.push(Channel {
        joint: joint("hips"),
        times: times.clone(),
        values: Keyframes::Translation(
            times
                .iter()
                .map(|&t| Vec3::new(0.0, HIP_HEIGHT, -WALK_SPEED * t))
                .collect(),
        ),
        step: false,
    });
    AnimationClip {
        name: "Stride".into(),
        duration: 1.0,
        channels,
        morph_channels: Vec::new(),
    }
}

/// The graph: one clip, the walk (named `Stride`, because the figure has a `Walk` of its own).
const WALK_GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Stride"}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
)
"#;

/// Walks the character for three seconds with the entity moved at `ratio` times the clip's
/// speed by the test rather than by the root motion, and returns the furthest the left ankle
/// slid over the ground (horizontally) in the middle of each of its last two stances. Its
/// height is foot placement's: the ground filter is still settling from the swing as the foot
/// lands, and lifts the ankle by a few millimetres over the stance, warped or not.
fn planted_drift(ratio: f32, warp: bool) -> f32 {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/rigs")
        .join(format!("stride_{}_{warp}", (ratio * 100.0) as u32));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().unwrap();
    model.animations.push(walk(&skeleton));
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    std::fs::write(dir.join("hero.animgraph.ron"), WALK_GRAPH).unwrap();
    write_character_with(
        &dir,
        ", animation_graph: Some(\"hero.animgraph.ron\"), root_motion: true",
        |rig| {
            for foot in &mut rig.feet {
                foot.stride.enabled = warp;
            }
        },
    );
    // Flat ground with its top at y = 0; the figure stands with its soles on it.
    let scene = r#"(entities: [
        (name: Some("Ground"),
         transform: (translation: (0.0, -0.2, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (5.0, 0.2, 20.0)))) ),
        (name: Some("Hero"),
         transform: (translation: (0.0, 0.02, 0.0)),
         character: Some((asset: "hero.character.ron", foot_placement: true))),
    ])"#;
    let mut world = world_with(&dir, scene, true);
    let hero = named(&world, "Hero");
    // The graph still takes the travel out of the clip; the test moves the entity instead.
    world
        .get_mut::<ackee_engine::animation_graph::AnimationGraph>(hero)
        .expect("an animation graph")
        .root_motion = false;
    let mut left = Vec::new();
    for _ in 0..180 {
        world.get_mut::<Transform>(hero).unwrap().translation.z -= ratio * WALK_SPEED / 60.0;
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.step_fixed(world);
        });
        ackee_engine::animation_graph::update_animation_graphs(&mut world);
        update_rigs(&mut world);
        left.push(joint_position(&world, hero, "leftFoot"));
    }
    if warp {
        let report = foot_report(&world, hero, "left_leg").unwrap();
        assert!(
            (report.stride_ratio - ratio).abs() < 0.01,
            "the stride ratio follows the speed: {} against {ratio}",
            report.stride_ratio
        );
    }
    // Step `n` shows the clip at about `(n + 1) / 60` seconds; the left foot is planted for
    // the first half of each second. The middle of the stance, past the weight's settling.
    [60usize, 120]
        .iter()
        .map(|&second| {
            let stance = &left[second + 9..second + 24];
            stance
                .iter()
                .map(|p| (*p - stance[0]).with_y(0.0).length())
                .fold(0.0f32, f32::max)
        })
        .fold(0.0f32, f32::max)
}

#[test]
fn a_warped_stride_keeps_its_planted_foot_still_at_other_speeds() {
    // The clip's own speed: the clip plants its feet, so they stand still with or without it.
    let own = planted_drift(1.0, false);
    println!("at the clip's speed: {:.2} mm", own * 1000.0);
    assert!(own < 0.01, "the clip itself slides {own} m");
    for ratio in [0.7, 1.4] {
        let warped = planted_drift(ratio, true);
        let sliding = planted_drift(ratio, false);
        println!(
            "at {ratio}x the clip's speed: {:.2} mm warped, {:.1} mm without",
            warped * 1000.0,
            sliding * 1000.0
        );
        assert!(
            warped < 0.01,
            "{ratio}x: the planted foot drifts {warped} m"
        );
        assert!(
            sliding > 0.03,
            "{ratio}x: without warping it slides {sliding} m"
        );
    }
}

#[test]
fn foot_features_switch_at_run_time_and_say_what_they_are() {
    let dir = scratch("switches");
    write_character(&dir, "");
    let scene = r#"(entities: [
        (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
        (name: Some("Prop")),
    ])"#;
    let mut world = world_with(&dir, scene, false);
    let (hero, prop) = (named(&world, "Hero"), named(&world, "Prop"));
    assert_eq!(foot_features(&world, hero, "left_leg"), Some(0));
    assert!(set_foot_features(
        &mut world,
        hero,
        None,
        FOOT_LOCK | FOOT_TOE_ROLL,
        true
    ));
    assert_eq!(
        foot_features(&world, hero, "right_leg"),
        Some(FOOT_LOCK | FOOT_TOE_ROLL)
    );
    assert!(set_foot_features(
        &mut world,
        hero,
        Some("left_leg"),
        FOOT_STRIDE_WARP,
        true
    ));
    assert!(set_foot_features(
        &mut world,
        hero,
        Some("right_leg"),
        FOOT_LOCK,
        false
    ));
    assert_eq!(foot_features(&world, hero, "left_leg"), Some(FOOT_FEATURES));
    assert_eq!(
        foot_features(&world, hero, "right_leg"),
        Some(FOOT_TOE_ROLL)
    );
    // Refused, and nothing changed: a foot it has not got, bits it does not know, an entity
    // with no rig.
    assert!(!set_foot_features(
        &mut world,
        hero,
        Some("tail"),
        FOOT_LOCK,
        true
    ));
    assert!(!set_foot_features(&mut world, hero, None, 8, true));
    assert!(!set_foot_features(&mut world, prop, None, FOOT_LOCK, true));
    assert_eq!(foot_features(&world, hero, "tail"), None);
    assert_eq!(foot_features(&world, prop, "left_leg"), None);
    assert_eq!(
        foot_features(&world, hero, "right_leg"),
        Some(FOOT_TOE_ROLL)
    );
    let report = foot_report(&world, hero, "left_leg").unwrap();
    assert!(!report.locked && report.toe_roll == 0.0 && report.stride_ratio == 1.0);
}
