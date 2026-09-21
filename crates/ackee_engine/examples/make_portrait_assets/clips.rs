//! Everything Ada plays: an idle, a stroll, two get-ups and a breath.
//!
//! The base ships a walk and an idle of its own, and they are the two the graph names, so this
//! module writes its own over them rather than beside them. That is not a stylistic choice. The
//! base's pair are written as rotations about a fixed axis on whatever joint plays each role,
//! which is exactly right for a leg -- a thigh runs down the model's own Y on every rig anybody
//! ships, so turning it about X swings it forward -- and exactly wrong for an arm on a rig bound
//! in an A-pose. MakeHuman's upper arm runs out and down along its own length, so `from_rotation_x`
//! on it is a roll in the socket: her arms stayed in the bind pose for all twelve hundred ticks
//! of the replay and her hands stuck out like a scarecrow's, while the same clip swung her legs
//! perfectly well.
//!
//! So these are written with [`ackee_anim::RolePose`], which poses a humanoid **by role in the
//! model's own space**: aim the upper arm down the body, turn the thigh forward about the
//! character's own right, spread a forearm's roll over the twist bones between the elbow and the
//! wrist. Nothing here names a joint, an axis or a convention; every direction is read off the
//! skeleton that is being posed. The same four clips would play on a T-posed Mixamo rig.
//!
//! `GetUpFront` and `GetUpBack` are the names `ackee_ragdoll` looks for when a knockdown ends --
//! a get-up with no clip of that name blends to whatever is playing and says so in the log -- so
//! they are named for the ragdoll rather than for the graph, and the graph's `GetUp` state plays
//! `GetUpFront`. They used to be written against joints called `hips` and `leftUpperArm`, which
//! this skeleton has not got; every channel was dropped, the clips went into the file with
//! nothing in them, the exporter left them out and the log said so every time she was knocked
//! over.

use ackee_anim::humanoid::{HumanoidRole as Role, Side};
use ackee_anim::{RolePose, clip_from_poses};
use ackee_asset::animation::{AnimationClip, JointPose, Skeleton};
use ackee_core::math::{Quat, Vec3};

/// Both sides, for the many places a pose is written once and applied twice.
const SIDES: [Side; 2] = [Side::Left, Side::Right];

/// Every clip Ada plays, in the order they are added to the model. `Walk` and `Idle` replace the
/// base's two of those names; the rest are new.
pub fn all(skeleton: &Skeleton) -> Vec<AnimationClip> {
    vec![
        walk(skeleton),
        idle(skeleton),
        get_up(skeleton, "GetUpFront", -1.0),
        get_up(skeleton, "GetUpBack", 1.0),
        breath(skeleton),
    ]
}

/// A pose with her arms hanging where a standing person's hang.
///
/// The numbers are the ones a life-drawing class gives: the upper arm a few degrees off the
/// body rather than clamped to it, the elbow carrying a little more, the forearm a touch
/// forward of the hip, the palms turned in towards the thighs, and the fingers not straight.
/// `sway` leans the whole of it, which is what makes the idle move at all.
fn relaxed(skeleton: &Skeleton, sway: f32) -> RolePose<'_> {
    let mut pose = RolePose::new(skeleton);
    let (up, forward) = (pose.up(), pose.forward());
    for side in SIDES {
        let out = pose.out(side);
        // Down the body, nine degrees out and a hair forward.
        pose.aim(
            Role::UpperArm(side),
            -up * 0.985 + out * 0.155 + forward * 0.03,
        );
        // The elbow, bent about twenty degrees and carried a little in front of her.
        pose.aim(
            Role::LowerArm(side),
            -up * 0.930 + out * 0.075 + forward * 0.36,
        );
        pose.aim(Role::Hand(side), -up * 0.905 + out * 0.02 + forward * 0.425);
        // The palm turns in towards the thigh, spread over the forearm's twist bones rather
        // than wrung out at the wrist.
        pose.twist(Role::LowerArm(side), 0.42 * sign(side));
        pose.curl_fingers(side, 0.26);
    }
    // The weight is never quite even: a slow lean about her own axis, and a little of it in the
    // chest so it is not the whole body turning as one.
    pose.turn(Role::Spine, Quat::from_axis_angle(up, 0.015 * sway));
    pose.turn(Role::Chest, Quat::from_axis_angle(up, 0.010 * sway));
    pose.turn(Role::Neck, Quat::from_axis_angle(up, -0.014 * sway));
    for side in SIDES {
        pose.turn(
            Role::UpperArm(side),
            Quat::from_axis_angle(forward, 0.022 * sway * sign(side)),
        );
    }
    pose
}

/// Which way round a mirrored angle goes on each side.
fn sign(side: Side) -> f32 {
    match side {
        Side::Left => 1.0,
        Side::Right => -1.0,
    }
}

/// Standing still: the relaxed pose, breathing weight from one foot to the other over two
/// seconds.
fn idle(skeleton: &Skeleton) -> AnimationClip {
    let keys: Vec<(f32, Vec<JointPose>)> = [(0.0, 1.0), (1.0, -1.0), (2.0, 1.0)]
        .iter()
        .map(|&(time, sway)| (time, relaxed(skeleton, sway).pose()))
        .collect();
    clip_from_poses("Idle", skeleton, &keys)
}

/// How far the legs swing in the stroll, in degrees, and how far the arms swing against them.
///
/// The legs are the base's own numbers, because the sample is measured against them: the
/// footstep events in `Ada.character.ron` are at 0.04 s and 0.54 s, which is just after each
/// leg reaches its extreme, and `crates/ackee_engine/tests/portrait.rs` holds every half-cycle
/// of the stroll to a sole that reaches the lawn. What is new is everything above the hips.
const SWING: [(f32, f32); 4] = [
    // (upper leg, lower leg) for the leading side at the start of the cycle.
    (26.0, -18.0),
    (0.0, 0.0),
    (-26.0, 6.0),
    (0.0, 0.0),
];

/// One second of stroll: the legs at their extremes at the start and the middle, the arms
/// swinging against them, and the hips rising a centimetre and a half over each step.
fn walk(skeleton: &Skeleton) -> AnimationClip {
    let times = [0.0, 0.25, 0.5, 0.75, 1.0];
    let keys: Vec<(f32, Vec<JointPose>)> = times
        .iter()
        .enumerate()
        .map(|(step, &time)| (time, stride(skeleton, step % 4)))
        .collect();
    clip_from_poses("Walk", skeleton, &keys)
}

/// The walk at one of its four phases.
fn stride(skeleton: &Skeleton, phase: usize) -> Vec<JointPose> {
    // A stride starts from the same shoulders and the same hands the idle has, so the crossfade
    // between the two states has nothing to travel but the swing itself.
    let mut pose = relaxed(skeleton, 0.0);
    let (up, right) = (pose.up(), pose.right());
    let turn = |degrees: f32| Quat::from_axis_angle(right, degrees.to_radians());
    for side in SIDES {
        // The right leg leads half a cycle after the left.
        let leg = (phase + 2 * usize::from(side == Side::Right)) % 4;
        let (thigh, shin) = SWING[leg];
        pose.turn(Role::UpperLeg(side), turn(thigh));
        pose.turn(Role::LowerLeg(side), turn(shin));
        // The arm swings against the leg on its own side, and the elbow closes as it comes
        // forward: an arm that swings stiff-elbowed reads as a soldier rather than a stroll.
        let arm = -thigh * 0.85;
        pose.turn(Role::UpperArm(side), turn(arm));
        pose.turn(Role::LowerArm(side), turn(arm.max(0.0) * 0.5 + 6.0));
    }
    // The shoulders counter the hips, which is most of what makes a walk look walked.
    let counter = SWING[phase % 4].0 * 0.05;
    pose.turn(Role::Chest, Quat::from_axis_angle(up, counter.to_radians()));
    pose.turn(
        Role::Hips,
        Quat::from_axis_angle(up, -counter.to_radians() * 0.5),
    );
    // And the hips rise on each stance leg: twice a cycle, which is the quarter phases.
    let lift = match phase % 2 {
        0 => 0.0,
        _ => 0.014,
    };
    pose.shift(Role::Hips, up * lift);
    pose.pose()
}

/// Rising from the floor to standing in one and a half seconds.
///
/// `lying` is which way up she is: -1 face down (the hips pitched forward onto the front), +1
/// face up. Both end in the idle's own pose, because the state that follows a get-up is the
/// idle and a get-up that ends anywhere else pops into it.
///
/// The hips' heights are fractions of where this rig's hips rest rather than metres, so the
/// clip is as right for a child as for Ada.
fn get_up(skeleton: &Skeleton, name: &str, lying: f32) -> AnimationClip {
    let times = [0.0, 0.45, 0.95, 1.5];
    // (hips height as a fraction of rest, hips forward in fractions of it, hips pitch, spine,
    // chest, left thigh, left shin, right thigh, right shin, upper arm, forearm)
    let frames: [[f32; 11]; 4] = [
        [
            0.183,
            0.0,
            84.0 * lying,
            -18.0 * lying,
            -12.0 * lying,
            18.0,
            -24.0,
            12.0,
            -20.0,
            -52.0,
            -64.0,
        ],
        [
            0.438,
            0.020,
            84.0 * lying * 0.45,
            22.0,
            14.0,
            74.0,
            -96.0,
            52.0,
            -70.0,
            -34.0,
            -40.0,
        ],
        [
            0.855, 0.010, -14.0, 10.0, 6.0, 36.0, -42.0, 22.0, -28.0, -12.0, -14.0,
        ],
        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    ];
    let keys: Vec<(f32, Vec<JointPose>)> = times
        .iter()
        .zip(&frames)
        .map(|(&time, frame)| (time, rising(skeleton, frame)))
        .collect();
    clip_from_poses(name, skeleton, &keys)
}

/// One frame of a get-up.
fn rising(skeleton: &Skeleton, frame: &[f32; 11]) -> Vec<JointPose> {
    let mut pose = relaxed(skeleton, 0.0);
    let (up, forward, right) = (pose.up(), pose.forward(), pose.right());
    let turn = |degrees: f32| Quat::from_axis_angle(right, degrees.to_radians());
    let rest = pose
        .joint(Role::Hips)
        .map_or(Vec3::ZERO, |hips| skeleton.joints[hips].rest.translation);
    let height = rest.dot(up);
    pose.shift(
        Role::Hips,
        up * (height * (frame[0] - 1.0)) + forward * (height * frame[1]),
    );
    pose.turn(Role::Hips, turn(frame[2]));
    pose.turn(Role::Spine, turn(frame[3]));
    pose.turn(Role::Chest, turn(frame[4]));
    for (side, legs) in SIDES
        .iter()
        .zip([(frame[5], frame[6]), (frame[7], frame[8])])
    {
        pose.turn(Role::UpperLeg(*side), turn(legs.0));
        pose.turn(Role::LowerLeg(*side), turn(legs.1));
    }
    for side in SIDES {
        pose.turn(Role::UpperArm(side), turn(frame[9]));
        pose.turn(Role::LowerArm(side), turn(frame[10]));
    }
    pose.pose()
}

/// A four-second breath, played as an additive layer over whatever the body is doing.
///
/// An additive pose is measured against the **rest** pose, so this clip is exactly the deviation
/// from rest the layer adds and nothing else: a chest that rises and falls and shoulders that
/// follow it a little, whether she is standing still or walking. It is the one clip here that
/// does not start from [`relaxed`], for that reason.
fn breath(skeleton: &Skeleton) -> AnimationClip {
    let keys: Vec<(f32, Vec<JointPose>)> = [(0.0, 0.0), (1.6, 1.0), (2.4, 0.71), (4.0, 0.0)]
        .iter()
        .map(|&(time, depth)| (time, breathing(skeleton, depth)))
        .collect();
    clip_from_poses("Breathe", skeleton, &keys)
}

/// The ribcage at one point in a breath, as a deviation from rest.
fn breathing(skeleton: &Skeleton, depth: f32) -> Vec<JointPose> {
    let mut pose = RolePose::new(skeleton);
    let right = pose.right();
    let turn = |degrees: f32| Quat::from_axis_angle(right, (degrees * depth).to_radians());
    pose.turn(Role::Chest, turn(-2.1));
    pose.turn(Role::UpperChest, turn(-1.4));
    for side in SIDES {
        pose.turn(Role::Shoulder(side), turn(-0.9));
    }
    pose.pose()
}
