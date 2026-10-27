//! Phase 80b: a quadruped's trot retargeted by chains onto a bigger quadruped with other
//! names, a shorter spine and tail, and legs split differently, against a reference clip
//! keyed by hand on the target.
//!
//! The source is a hound: legs 0.6 m long (thigh and shin half each), a 0.8 m body of three
//! spine joints, a five-joint tail. The target is a wolf at 1.4 times the size: legs 0.84 m
//! split 60/40, a 1.12 m body of two spine joints, a three-joint tail, every joint named
//! differently. The clip trots on the spot and travels 0.9 m a second.
//!
//! The **reference** is the trot authored for the wolf directly: the same angles on each leg
//! (the legs have the same joints), the spine's and tail's sway shared over the joints the
//! wolf has so the first and last bones of each turn as the hound's do, and the travel scaled
//! by the ratio of the hips' heights. Retargeted without IK goals, every joint of the wolf
//! must be within a millimetre and a tenth of a degree of the reference at every sample.
//! With IK goals on the legs, every foot must be where the hound's is from its hips, scaled,
//! within a millimetre -- which the reference, whose legs are split differently, is not --
//! so a foot on the hound's ground is on the wolf's.

use std::f32::consts::TAU;

use ackee_anim::chains::find_chains;
use ackee_anim::ik::ModelPose;
use ackee_anim::{ChainMap, ChainPair, ChainRetargeter, RootMode};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Quat, Vec3};

/// What a quadruped is called and how it is built.
struct Build {
    names: Names,
    height: f32,
    body: f32,
    spine: usize,
    tail: usize,
    /// The thigh's share of the leg.
    thigh: f32,
}

struct Names {
    pelvis: &'static str,
    spine: fn(usize) -> String,
    neck: &'static str,
    head: &'static str,
    /// Upper, lower and end of a leg: back or front, left or right.
    leg: fn(bool, bool, usize) -> String,
    tail: fn(usize) -> String,
}

/// The joints, and where each kind is.
struct Quadruped {
    skeleton: Skeleton,
    spine: Vec<usize>,
    neck: [usize; 2],
    /// Back left, back right, front left, front right: upper, lower, end.
    legs: [[usize; 3]; 4],
    tail: Vec<usize>,
}

fn joint(name: String, parent: Option<usize>, at: Vec3) -> Joint {
    Joint {
        name,
        parent,
        rest: JointPose {
            translation: at,
            ..Default::default()
        },
    }
}

fn quadruped(b: &Build) -> Quadruped {
    let mut joints = vec![joint(
        b.names.pelvis.into(),
        None,
        Vec3::new(0.0, b.height, 0.0),
    )];
    let add = |joints: &mut Vec<Joint>, name: String, parent: usize, at: Vec3| {
        joints.push(joint(name, Some(parent), at));
        joints.len() - 1
    };
    let half_width = 0.12 * b.height;
    let mut spine = Vec::new();
    let mut parent = 0;
    for i in 0..b.spine {
        parent = add(
            &mut joints,
            (b.names.spine)(i),
            parent,
            Vec3::new(0.0, 0.0, b.body / b.spine as f32),
        );
        spine.push(parent);
    }
    let chest = parent;
    let neck = add(
        &mut joints,
        b.names.neck.into(),
        chest,
        Vec3::new(0.0, 0.2 * b.height, 0.1 * b.height),
    );
    let head = add(
        &mut joints,
        b.names.head.into(),
        neck,
        Vec3::new(0.0, 0.1 * b.height, 0.15 * b.height),
    );
    let mut legs = [[0; 3]; 4];
    for (index, (back, left)) in [(true, true), (true, false), (false, true), (false, false)]
        .into_iter()
        .enumerate()
    {
        let root = if back { 0 } else { chest };
        let x = if left { half_width } else { -half_width };
        let upper = add(
            &mut joints,
            (b.names.leg)(back, left, 0),
            root,
            Vec3::new(x, 0.0, 0.0),
        );
        let lower = add(
            &mut joints,
            (b.names.leg)(back, left, 1),
            upper,
            Vec3::new(0.0, -b.height * b.thigh, 0.0),
        );
        let end = add(
            &mut joints,
            (b.names.leg)(back, left, 2),
            lower,
            Vec3::new(0.0, -b.height * (1.0 - b.thigh), 0.0),
        );
        legs[index] = [upper, lower, end];
    }
    let mut tail = Vec::new();
    let mut parent = 0;
    for i in 0..b.tail {
        let step = if i == 0 {
            0.1 * b.body
        } else {
            0.5 * b.body / b.tail as f32
        };
        parent = add(
            &mut joints,
            (b.names.tail)(i),
            parent,
            Vec3::new(0.0, 0.0, -step),
        );
        tail.push(parent);
    }
    Quadruped {
        skeleton: Skeleton {
            joints,
            ..Default::default()
        },
        spine,
        neck: [neck, head],
        legs,
        tail,
    }
}

fn hound() -> Build {
    Build {
        names: Names {
            pelvis: "pelvis",
            spine: |i| format!("spine{}", i + 1),
            neck: "neck",
            head: "head",
            leg: |back, left, k| {
                let part = match (back, k) {
                    (true, 0) => "thigh",
                    (true, 1) => "shin",
                    (true, _) => "foot",
                    (false, 0) => "upper",
                    (false, 1) => "fore",
                    (false, _) => "paw",
                };
                format!("{part}_{}", if left { 'l' } else { 'r' })
            },
            tail: |i| format!("tail{}", i + 1),
        },
        height: 0.6,
        body: 0.8,
        spine: 3,
        tail: 5,
        thigh: 0.5,
    }
}

fn wolf() -> Build {
    Build {
        names: Names {
            pelvis: "Hips",
            spine: |i| format!("Spine.{:03}", i + 1),
            neck: "Neck",
            head: "Head",
            leg: |back, left, k| {
                format!(
                    "Leg.{}.{}.{}",
                    if back { "Back" } else { "Front" },
                    if left { "L" } else { "R" },
                    k + 1
                )
            },
            tail: |i| format!("Tail.{:03}", i + 1),
        },
        height: 0.84,
        body: 1.12,
        spine: 2,
        tail: 3,
        thigh: 0.6,
    }
}

const RATE: f32 = 30.0;
const SCALE: f32 = 1.4;
const TRAVEL: f32 = 0.9;

/// The trot's angles at `t`: each leg's thigh swing and knee bend, the spine's and tail's
/// sway per joint, the neck's nod, and the hips' bob.
struct Trot {
    swing: [f32; 4],
    knee: [f32; 4],
    sway: f32,
    wag: f32,
    nod: f32,
    bob: f32,
}

fn trot(t: f32) -> Trot {
    // Diagonal pairs together: back left with front right.
    let phases = [0.0, 0.5, 0.5, 0.0];
    let at = |i: usize| TAU * (t + phases[i]);
    Trot {
        swing: [0, 1, 2, 3].map(|i| 0.35 * at(i).sin()),
        // The knee folds only while the foot is in the air (the second half of a stride).
        knee: [0, 1, 2, 3].map(|i| -0.6 * (-at(i).sin()).max(0.0)),
        sway: 0.04 * (TAU * t).sin(),
        wag: 0.12 * (TAU * t).sin(),
        nod: 0.08 * (2.0 * TAU * t).sin(),
        bob: 0.015 * (2.0 * TAU * t).cos(),
    }
}

fn rotation_channel(joint: usize, times: &[f32], value: impl Fn(f32) -> Quat) -> Channel {
    Channel {
        joint,
        times: times.to_vec(),
        values: Keyframes::Rotation(times.iter().map(|&t| value(t)).collect()),
        step: false,
    }
}

/// The trot keyed on a quadruped: the leg angles as they are, `spine_shares` and
/// `tail_shares` the multiples of the sway each spine and tail joint turns by locally, and
/// the travel scaled by `scale`.
fn trot_clip(q: &Quadruped, height: f32, scale: f32, spine: &[f32], tail: &[f32]) -> AnimationClip {
    let times: Vec<f32> = (0..=RATE as usize).map(|i| i as f32 / RATE).collect();
    let mut channels = Vec::new();
    channels.push(Channel {
        joint: 0,
        times: times.clone(),
        values: Keyframes::Translation(
            times
                .iter()
                .map(|&t| Vec3::new(0.0, height + trot(t).bob * scale, TRAVEL * scale * t))
                .collect(),
        ),
        step: false,
    });
    for (leg, joints) in q.legs.iter().enumerate() {
        channels.push(rotation_channel(joints[0], &times, |t| {
            Quat::from_rotation_x(trot(t).swing[leg])
        }));
        channels.push(rotation_channel(joints[1], &times, |t| {
            Quat::from_rotation_x(trot(t).knee[leg])
        }));
    }
    for (&joint, &share) in q.spine.iter().zip(spine) {
        channels.push(rotation_channel(joint, &times, move |t| {
            Quat::from_rotation_y(share * trot(t).sway)
        }));
    }
    for (&joint, &share) in q.tail.iter().zip(tail) {
        channels.push(rotation_channel(joint, &times, move |t| {
            Quat::from_rotation_y(share * trot(t).wag)
        }));
    }
    channels.push(rotation_channel(q.neck[0], &times, |t| {
        Quat::from_rotation_x(trot(t).nod)
    }));
    AnimationClip {
        name: "Trot".into(),
        duration: 1.0,
        channels,
        morph_channels: Vec::new(),
    }
}

fn name(q: &Quadruped, joint: usize) -> String {
    q.skeleton.joints[joint].name.clone()
}

/// The map from the hound to the wolf, written out.
fn map(source: &Quadruped, target: &Quadruped, ik: bool) -> ChainMap {
    let pair = |label: &str, s: (usize, usize), t: (usize, usize), ik: bool| ChainPair {
        name: label.into(),
        source: (name(source, s.0), name(source, s.1)),
        target: (name(target, t.0), name(target, t.1)),
        ik,
    };
    let last = |v: &[usize]| v[v.len() - 1];
    let mut chains = vec![
        pair(
            "spine",
            (source.spine[0], last(&source.spine)),
            (target.spine[0], last(&target.spine)),
            false,
        ),
        pair(
            "neck",
            (source.neck[0], source.neck[1]),
            (target.neck[0], target.neck[1]),
            false,
        ),
    ];
    for leg in 0..4 {
        let (s, t) = (source.legs[leg], target.legs[leg]);
        chains.push(pair(&format!("leg {leg}"), (s[0], s[2]), (t[0], t[2]), ik));
    }
    chains.push(pair(
        "tail",
        (source.tail[0], last(&source.tail)),
        (target.tail[0], last(&target.tail)),
        false,
    ));
    ChainMap {
        source_root: name(source, 0),
        target_root: name(target, 0),
        root: RootMode::Scaled,
        chains,
    }
}

fn model(skeleton: &Skeleton, clip: &AnimationClip, t: f32) -> ModelPose {
    let mut pose = skeleton.rest_pose();
    clip.sample(t, &mut pose);
    ModelPose::new(skeleton, &pose)
}

#[test]
fn a_trot_retargets_onto_a_bigger_quadruped_within_a_millimetre_of_the_reference() {
    let (hound, wolf) = (quadruped(&hound()), quadruped(&wolf()));
    let source = trot_clip(&hound, 0.6, 1.0, &[1.0; 3], &[1.0; 5]);
    // On the wolf the spine's two joints turn as the hound's first and last do (1 and 3
    // sways from rest), and the tail's three as its first, middle and last (1, 3 and 5):
    // locally 1 and 2, and 1, 2 and 2.
    let reference = trot_clip(&wolf, 0.84, SCALE, &[1.0, 2.0], &[1.0, 2.0, 2.0]);

    let retargeter =
        ChainRetargeter::new(&hound.skeleton, &wolf.skeleton, &map(&hound, &wolf, false))
            .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        (retargeter.scale - SCALE).abs() < 1e-5,
        "{}",
        retargeter.scale
    );
    let baked = retargeter.retarget_clip(&source, RATE);
    assert_eq!(baked.duration, 1.0);

    let mut worst = (0.0f32, 0.0f32);
    for i in 0..=RATE as usize {
        let t = i as f32 / RATE;
        let (got, want) = (
            model(&wolf.skeleton, &baked, t),
            model(&wolf.skeleton, &reference, t),
        );
        for joint in 0..wolf.skeleton.joints.len() {
            let distance = got.positions[joint].distance(want.positions[joint]);
            let angle = got.rotations[joint]
                .angle_between(want.rotations[joint])
                .to_degrees();
            worst = (worst.0.max(distance), worst.1.max(angle));
            assert!(
                distance < 1e-3 && angle < 0.1,
                "{} at {t}: {distance} m, {angle} deg",
                name(&wolf, joint)
            );
        }
    }
    println!("worst: {:.6} m, {:.4} deg", worst.0, worst.1);
}

#[test]
fn ik_goals_put_the_bigger_quadrupeds_feet_where_the_scaled_feet_are() {
    let (hound, wolf) = (quadruped(&hound()), quadruped(&wolf()));
    let source = trot_clip(&hound, 0.6, 1.0, &[1.0; 3], &[1.0; 5]);
    let reference = trot_clip(&wolf, 0.84, SCALE, &[1.0, 2.0], &[1.0, 2.0, 2.0]);
    let retargeter =
        ChainRetargeter::new(&hound.skeleton, &wolf.skeleton, &map(&hound, &wolf, true))
            .unwrap_or_else(|e| panic!("{e}"));
    let baked = retargeter.retarget_clip(&source, RATE);
    let mut reference_miss = 0.0f32;
    for i in 0..=RATE as usize {
        let t = i as f32 / RATE;
        let (from, got, plain) = (
            model(&hound.skeleton, &source, t),
            model(&wolf.skeleton, &baked, t),
            model(&wolf.skeleton, &reference, t),
        );
        for leg in 0..4 {
            let (s, w) = (hound.legs[leg][2], wolf.legs[leg][2]);
            let wanted = got.positions[0] + (from.positions[s] - from.positions[0]) * SCALE;
            let miss = got.positions[w].distance(wanted);
            assert!(miss < 1e-3, "leg {leg} at {t}: {miss} m from its goal");
            reference_miss = reference_miss.max(plain.positions[w].distance(wanted));
            // Heights scale with the hips, so a foot on the hound's ground is on the wolf's.
            let height = from.positions[s].y * SCALE;
            assert!(
                (got.positions[w].y - height).abs() < 1e-3,
                "leg {leg} at {t}"
            );
        }
    }
    assert!(
        reference_miss > 0.01,
        "the wolf's own leg split puts its feet elsewhere without the goals: {reference_miss}"
    );
}

/// A chain pair as compared: source ends, target ends, IK.
type Pairing = ((String, String), (String, String), bool);

#[test]
fn the_map_is_found_from_the_two_skeletons_shapes() {
    let (hound, wolf) = (quadruped(&hound()), quadruped(&wolf()));
    let written = map(&hound, &wolf, true);
    let found = ChainMap::detect(&hound.skeleton, &wolf.skeleton);
    assert_eq!(found.source_root, "pelvis");
    assert_eq!(found.target_root, "Hips");
    let pairs = |m: &ChainMap| {
        let mut out: Vec<Pairing> = m
            .chains
            .iter()
            .map(|c| (c.source.clone(), c.target.clone(), c.ik))
            .collect();
        out.sort();
        out
    };
    assert_eq!(pairs(&found), pairs(&written));
    assert_eq!(find_chains(&hound.skeleton).len(), 7);
}

#[test]
fn retargeting_at_run_time_matches_the_baked_clip_and_repeats_to_the_bit() {
    let (hound, wolf) = (quadruped(&hound()), quadruped(&wolf()));
    let source = trot_clip(&hound, 0.6, 1.0, &[1.0; 3], &[1.0; 5]);
    let retargeter =
        ChainRetargeter::new(&hound.skeleton, &wolf.skeleton, &map(&hound, &wolf, true)).unwrap();
    let baked = retargeter.retarget_clip(&source, RATE);
    for i in 0..=RATE as usize {
        let t = i as f32 / RATE;
        let mut pose = hound.skeleton.rest_pose();
        source.sample(t, &mut pose);
        let (a, b) = (
            retargeter.retarget_pose(&pose),
            retargeter.retarget_pose(&pose),
        );
        assert_eq!(a, b, "the same pose gives the same bits");
        let live = ModelPose::new(&wolf.skeleton, &a);
        let from_clip = model(&wolf.skeleton, &baked, t);
        for (p, q) in live.positions.iter().zip(&from_clip.positions) {
            assert!(p.distance(*q) < 1e-4);
        }
    }
}
