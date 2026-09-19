//! Animators in the game schedule: frame-driven ones sample once per frame in the update
//! stage, fixed-step ones once per fixed step before physics.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton,
};
use ackee_engine::game::{add_game_systems, labels};
use ackee_engine::prelude::*;

/// One joint sliding along X at 1 m/s.
fn slider() -> Animator {
    let skeleton = Skeleton {
        joints: vec![Joint {
            name: "root".into(),
            parent: None,
            rest: JointPose::default(),
        }],
        inverse_bind: vec![Mat4::IDENTITY],
        root: Mat4::IDENTITY,
    };
    let clip = AnimationClip {
        name: "Slide".into(),
        duration: 10.0,
        channels: vec![Channel {
            joint: 0,
            times: vec![0.0, 10.0],
            values: Keyframes::Translation(vec![Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    let mut animator = Animator::new(Arc::new(skeleton), Arc::new(vec![clip]));
    animator.play("Slide", 0.0, false);
    animator
}

#[test]
fn fixed_step_animators_sample_every_fixed_step_before_physics() {
    let mut app = App::new();
    // Exactly two fixed steps per frame (the same nanoseconds `FixedTime::default` uses).
    app.set_fixed_delta(Some(Duration::from_secs_f64(1.0 / 60.0) * 2));
    add_game_systems(app.schedule_mut(), false);
    let frame = app.world_mut().spawn_bundle(slider());
    let mut fixed = slider();
    fixed.fixed_step = true;
    let fixed = app.world_mut().spawn_bundle(fixed);

    // Where each animator's root is at every physics step, as physics would see it.
    let seen: Arc<Mutex<Vec<(f32, f32)>>> = Arc::default();
    let record = seen.clone();
    app.add_system_to(
        Stage::FixedUpdate,
        system(move |world: &mut World| {
            let x = |e| world.get::<Animator>(e).unwrap().pose()[0].translation.x;
            record.lock().unwrap().push((x(frame), x(fixed)));
        })
        .after(labels::ANIMATION_FIXED)
        .before(labels::PHYSICS),
    );
    let world = app.run_simulation(3).unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 6, "three frames of two fixed steps");
    let step = 1.0 / 60.0;
    for (i, (frame_x, fixed_x)) in seen.iter().enumerate() {
        let expected = (i + 1) as f32 * step;
        assert!(
            (fixed_x - expected).abs() < 1e-4,
            "step {i}: fixed animator at {fixed_x}, expected {expected}"
        );
        // The frame animator only moves in the update stage, after the fixed steps: both
        // steps of a frame see the previous frame's pose.
        let expected = (i / 2) as f32 * 2.0 * step;
        assert!(
            (frame_x - expected).abs() < 1e-4,
            "step {i}: frame animator at {frame_x}, expected {expected}"
        );
    }
    // After three frames both have played 0.1 s.
    for e in [frame, fixed] {
        let x = world.get::<Animator>(e).unwrap().pose()[0].translation.x;
        assert!((x - 0.1).abs() < 1e-4, "{x}");
    }
}
