//! Ragdolls against a real physics world: resting, hand-off from animation, powered
//! tracking, getting up and rewinding.

use std::sync::Arc;

use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::{Collider, ColliderDesc, Physics, ShapeDesc};
use ackee_ragdoll::{
    GenerateOptions, Ragdoll, RagdollMode, drive_ragdolls, generate, read_back_ragdolls,
};
use ackee_render::animation::Animator;
use ackee_scene::Transform;

const STEP: f32 = 1.0 / 60.0;

/// A humanoid in Blender-style naming, standing on the ground plane with its hips 0.9 m up,
/// facing -Z. Joint positions are model-space; rest poses are relative to the parent.
fn humanoid() -> Skeleton {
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
    Skeleton {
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
    }
}

fn clips() -> Vec<AnimationClip> {
    let still = |name: &str| AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: Vec::new(),
        morph_channels: Vec::new(),
    };
    // The hips walk along +X at 1 m/s for ten seconds.
    let walk = AnimationClip {
        name: "Walk".into(),
        duration: 10.0,
        channels: vec![Channel {
            joint: 0,
            times: vec![0.0, 10.0],
            values: Keyframes::Translation(vec![
                Vec3::new(0.0, 0.9, 0.0),
                Vec3::new(10.0, 0.9, 0.0),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    // Both arms raised 60° about Z, the head turned 30° about Y, held.
    let pose = AnimationClip {
        name: "Pose".into(),
        duration: 1.0,
        channels: vec![
            Channel {
                joint: 7,
                times: vec![0.0],
                values: Keyframes::Rotation(vec![Quat::from_rotation_z(60f32.to_radians())]),
                step: true,
            },
            Channel {
                joint: 9,
                times: vec![0.0],
                values: Keyframes::Rotation(vec![Quat::from_rotation_z(-60f32.to_radians())]),
                step: true,
            },
            Channel {
                joint: 2,
                times: vec![0.0],
                values: Keyframes::Rotation(vec![Quat::from_rotation_y(30f32.to_radians())]),
                step: true,
            },
        ],
        morph_channels: Vec::new(),
    };
    vec![
        still("Idle"),
        walk,
        pose,
        still("GetUpFront"),
        still("GetUpBack"),
    ]
}

struct Stage {
    world: World,
    character: Entity,
}

impl Stage {
    fn new(gravity: Vec3) -> Self {
        let mut world = World::new();
        let mut physics = Physics::default();
        physics.set_gravity(gravity);
        world.insert_resource(physics);
        world.spawn_bundle((
            Transform::from_xyz(0.0, -0.5, 0.0),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid {
                    half_extents: [20.0, 0.5, 20.0],
                },
                ..Default::default()
            }),
        ));
        let skeleton = Arc::new(humanoid());
        let asset = generate(&skeleton, None, &GenerateOptions::default()).expect("a humanoid");
        assert_eq!(asset.bones.len(), 11, "every joint has a role");
        asset.validate(&skeleton).unwrap();
        let mut animator = Animator::new(skeleton, Arc::new(clips()));
        animator.play("Idle", 0.0, true);
        animator.update(0.0);
        let character = world.spawn_bundle((
            Transform::default(),
            animator,
            Ragdoll::new(Arc::new(asset)),
        ));
        Self { world, character }
    }

    /// One fixed step in the game's order: sample, drive, physics, read back.
    fn tick(&mut self) {
        for animator in self.world.query::<&mut Animator>() {
            animator.advance(STEP);
            animator.sample();
        }
        drive_ragdolls(&mut self.world);
        self.world
            .resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
        read_back_ragdolls(&mut self.world, STEP);
    }

    fn ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.tick();
        }
    }

    fn ragdoll(&mut self) -> &mut Ragdoll {
        self.world.get_mut::<Ragdoll>(self.character).unwrap()
    }

    fn animator(&mut self) -> &mut Animator {
        self.world.get_mut::<Animator>(self.character).unwrap()
    }

    fn physics(&self) -> &Physics {
        self.world.resource::<Physics>().unwrap()
    }

    fn bone_count(&self) -> usize {
        self.world
            .get::<Ragdoll>(self.character)
            .unwrap()
            .bone_names()
            .count()
    }

    /// Total linear momentum of the bones (kg·m/s).
    fn momentum(&self) -> Vec3 {
        let ragdoll = self.world.get::<Ragdoll>(self.character).unwrap();
        let physics = self.physics();
        (0..self.bone_count())
            .filter_map(|i| {
                let id = ragdoll.bone_id(i)?;
                Some(physics.bone_velocity(id)?.0 * physics.bone_mass(id)?)
            })
            .sum()
    }

    fn total_mass(&self) -> f32 {
        let ragdoll = self.world.get::<Ragdoll>(self.character).unwrap();
        let physics = self.physics();
        (0..self.bone_count())
            .filter_map(|i| physics.bone_mass(ragdoll.bone_id(i)?))
            .sum()
    }
}

#[test]
fn generated_ragdoll_rests_without_nans_or_joint_error() {
    let mut stage = Stage::new(Vec3::new(0.0, -9.81, 0.0));
    stage.ragdoll().set_mode(RagdollMode::Dynamic, 0.0);
    stage.ticks(600);
    let ragdoll = stage.world.get::<Ragdoll>(stage.character).unwrap();
    let physics = stage.physics();
    let hips = ragdoll.bone_transform(0).unwrap().0;
    assert!(hips.y < 0.5 && hips.y > 0.0, "fell onto the floor: {hips}");
    let mut worst = 0.0f32;
    for i in 0..ragdoll.bone_names().count() {
        let (position, rotation) = ragdoll.bone_transform(i).unwrap();
        assert!(position.is_finite() && rotation.is_finite(), "bone {i}");
        assert!(position.y > -0.1, "bone {i} through the floor: {position}");
        if let Some(joint) = ragdoll.bone_joint_id(i) {
            worst = worst.max(physics.bone_joint_error(joint).unwrap());
        }
    }
    assert!(worst < 0.01, "joint error {worst} m");
    // Bones have the same speed as the ground: at rest.
    let momentum = stage.momentum();
    assert!(momentum.length() < 0.5, "still moving: {momentum}");
    // A ray from inside the hips' box names the character and the bone.
    let (_, hips_rotation) = ragdoll.bone_transform(0).unwrap();
    let center = hips + hips_rotation * Vec3::from(ragdoll.asset.bones[0].offset);
    let hit = stage
        .physics()
        .raycast(center, Vec3::NEG_Y, 5.0, None)
        .expect("hits a bone");
    assert_eq!(hit.entity, stage.character);
    assert_eq!(hit.bone, Some(0));
    // The animator shows the fallen pose, not the idle one.
    let animator = stage.world.get::<Animator>(stage.character).unwrap();
    let final_pose = animator.final_pose();
    assert!(
        (final_pose[0].translation - animator.pose()[0].translation).length() > 0.3,
        "the root joint follows the hips body"
    );
    assert!(animator.overrides().iter().all(Option::is_some));
}

#[test]
fn kinematic_to_dynamic_keeps_momentum() {
    let mut stage = Stage::new(Vec3::ZERO);
    stage.animator().play("Walk", 0.0, false);
    stage.ticks(30);
    assert!(
        stage.physics().bone_is_kinematic(
            stage
                .world
                .get::<Ragdoll>(stage.character)
                .unwrap()
                .bone_id(0)
                .unwrap()
        ) == Some(true)
    );
    let before = stage.momentum();
    let expected = stage.total_mass() * 1.0;
    assert!(
        (before.x - expected).abs() < 0.05 * expected,
        "walking at 1 m/s: {before} for {expected} kg"
    );
    stage.ragdoll().set_mode(RagdollMode::Dynamic, 0.0);
    stage.tick();
    let after = stage.momentum();
    assert!(
        (after - before).length() < 0.05 * before.length(),
        "momentum kept: {before} -> {after}"
    );
    assert_eq!(stage.ragdoll().blend(), 1.0);
}

#[test]
fn powered_mode_tracks_the_animation() {
    let mut stage = Stage::new(Vec3::ZERO);
    // Built standing still, then asked to raise its arms and turn its head.
    stage.ticks(2);
    stage.animator().play("Pose", 0.0, true);
    {
        let ragdoll = stage.ragdoll();
        ragdoll.balance = 1.0;
        ragdoll.set_mode(RagdollMode::Powered, 0.0);
    }
    stage.ticks(180);
    let ragdoll = stage.world.get::<Ragdoll>(stage.character).unwrap();
    let animator = stage.world.get::<Animator>(stage.character).unwrap();
    let targets = animator.skeleton().global_poses(animator.pose());
    let mut total = 0.0f32;
    let count = ragdoll.bone_names().count();
    for i in 0..count {
        let joint = ragdoll.bone_joint(i).unwrap();
        let (_, target, _) = targets[joint].to_scale_rotation_translation();
        let (_, rotation) = ragdoll.bone_transform(i).unwrap();
        let error = (target * rotation.inverse())
            .to_axis_angle()
            .1
            .abs()
            .to_degrees();
        let error = if error > 180.0 { 360.0 - error } else { error };
        total += error;
    }
    let mean = total / count as f32;
    assert!(mean < 5.0, "mean error {mean}°");
    assert!(
        stage
            .physics()
            .bone_is_kinematic(ragdoll.bone_id(0).unwrap())
            == Some(false)
    );
}

#[test]
fn partial_mode_leaves_the_legs_kinematic() {
    let mut stage = Stage::new(Vec3::ZERO);
    stage.ragdoll().set_mode(
        RagdollMode::Partial {
            root_bone: "spine".into(),
        },
        0.0,
    );
    stage.ticks(2);
    let ragdoll = stage.world.get::<Ragdoll>(stage.character).unwrap();
    let physics = stage.physics();
    let kinematic = |name: &str| {
        physics
            .bone_is_kinematic(ragdoll.bone_id(ragdoll.bone_index(name).unwrap()).unwrap())
            .unwrap()
    };
    assert!(kinematic("hips") && kinematic("thigh.L") && kinematic("shin.R"));
    assert!(!kinematic("spine") && !kinematic("head") && !kinematic("forearm.R"));
}

#[test]
fn get_up_ends_on_the_animation_pose() {
    let mut stage = Stage::new(Vec3::new(0.0, -9.81, 0.0));
    // Knocked over sideways.
    stage.ragdoll().set_mode(RagdollMode::Dynamic, 0.0);
    stage.tick();
    stage
        .ragdoll()
        .apply_impulse(2, Vec3::new(40.0, 0.0, -20.0), Vec3::new(0.0, 1.5, 0.0));
    stage.ticks(240);
    let hips_before = stage
        .world
        .get::<Ragdoll>(stage.character)
        .unwrap()
        .bone_transform(0)
        .unwrap()
        .0;
    assert!(hips_before.y < 0.5, "lying down: {hips_before}");

    stage.ragdoll().get_up(0.5);
    stage.tick();
    let transform = *stage.world.get::<Transform>(stage.character).unwrap();
    assert!(
        (transform.translation.x - hips_before.x).abs() < 0.3
            && (transform.translation.z - hips_before.z).abs() < 0.3,
        "moved under the hips: {transform:?} vs {hips_before}"
    );
    // The origin goes as far below the ground as it sits below the rest pose's lowest bone.
    assert!(
        transform.translation.y.abs() < 0.2,
        "on the ground: {}",
        transform.translation.y
    );
    let face_up = stage.ragdoll().last_get_up_face_up().expect("started");
    let clip = if face_up { "GetUpBack" } else { "GetUpFront" };
    assert_eq!(stage.animator().current(), Some(clip));
    assert!(stage.ragdoll().is_getting_up());
    assert!(stage.ragdoll().blend() < 1.0 && stage.ragdoll().blend() > 0.0);

    stage.ticks(31);
    let ragdoll = stage.world.get::<Ragdoll>(stage.character).unwrap();
    assert!(!ragdoll.is_getting_up());
    assert_eq!(ragdoll.blend(), 0.0);
    assert_eq!(ragdoll.mode(), &RagdollMode::Kinematic);
    let animator = stage.world.get::<Animator>(stage.character).unwrap();
    assert!(animator.overrides().iter().all(Option::is_none));
    assert_eq!(
        animator.final_pose(),
        animator.pose(),
        "exactly the animation"
    );
    // The bodies follow the animation again.
    let physics = stage.physics();
    assert!(physics.bone_is_kinematic(ragdoll.bone_id(0).unwrap()) == Some(true));
}

#[test]
fn snapshot_and_restore_resimulate_identically() {
    let mut stage = Stage::new(Vec3::new(0.0, -9.81, 0.0));
    stage.ragdoll().set_mode(RagdollMode::Dynamic, 0.0);
    stage.tick();
    stage
        .ragdoll()
        .apply_impulse(2, Vec3::new(30.0, 0.0, 10.0), Vec3::new(0.0, 1.5, 0.0));
    stage.ticks(60);
    let snapshot = stage.physics().snapshot(&stage.world);
    let ragdoll = stage.world.get::<Ragdoll>(stage.character).unwrap().clone();
    let animator = stage
        .world
        .get::<Animator>(stage.character)
        .unwrap()
        .clone();
    let transform = *stage.world.get::<Transform>(stage.character).unwrap();

    stage.ticks(60);
    let first = stage.physics().world_hash();
    let first_pose = stage
        .world
        .get::<Animator>(stage.character)
        .unwrap()
        .final_pose();

    stage
        .world
        .resource_scope::<Physics, _>(|world, physics| physics.restore(world, &snapshot));
    stage.world.insert(stage.character, ragdoll).unwrap();
    stage.world.insert(stage.character, animator).unwrap();
    stage.world.insert(stage.character, transform).unwrap();
    stage.ticks(60);
    assert_eq!(stage.physics().world_hash(), first);
    assert_eq!(
        stage
            .world
            .get::<Animator>(stage.character)
            .unwrap()
            .final_pose(),
        first_pose
    );
}
