//! BVH motion capture: a CMU-style file's hierarchy, channel orders and frame rate, its clip
//! retargeted onto a MakeHuman character with the feet on the ground, and a malformed file
//! refused with its line.

use std::path::{Path, PathBuf};

use ackee_anim::retarget::{RetargetProfile, retarget_clip};
use ackee_asset::ModelData;
use ackee_asset::animation::{AnimationClip, Skeleton};
use ackee_import::bvh::{self, Bvh, ChannelKind};
use ackee_import::{ImportRequest, ImportSettings, ModelSettings, SourceFormat};
use glam::{Quat, Vec3};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cmu_style.bvh")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-bvh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn read(path: &Path, settings: &ImportSettings) -> (ModelData, Vec<String>) {
    let source = ackee_import::read_source(path, settings).unwrap();
    assert_eq!(source.format, SourceFormat::Bvh);
    (source.model, source.warnings)
}

/// The rotation a BVH means by these channels, applied in the order given.
fn euler(turns: &[(Vec3, f32)]) -> Quat {
    turns
        .iter()
        .fold(Quat::IDENTITY, |q, &(axis, degrees)| {
            q * Quat::from_axis_angle(axis, degrees.to_radians())
        })
        .normalize()
}

fn same_rotation(a: Quat, b: Quat) -> bool {
    a.dot(b).abs() > 1.0 - 1e-6
}

#[test]
fn a_cmu_style_file_imports_with_its_hierarchy_channel_orders_and_frame_rate() {
    assert_eq!(
        SourceFormat::of(Path::new("takes/02_01.BVH")),
        Some(SourceFormat::Bvh)
    );
    assert!(SourceFormat::EXTENSIONS.contains(&"bvh"));
    assert_eq!(SourceFormat::Bvh.label(), "BVH");

    let (model, warnings) = read(&fixture(), &ImportSettings::default());
    assert!(model.primitives.is_empty() && model.materials.is_empty());
    let skeleton = model.skeleton.as_ref().expect("a BVH is a skeleton");

    // Every joint and end site, parents before children, in the file's order.
    let names: Vec<&str> = skeleton.joints.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(
        names[..8],
        [
            "Hips",
            "LHipJoint",
            "LeftUpLeg",
            "LeftLeg",
            "LeftFoot",
            "LeftToeBase",
            "LeftToeBase_end",
            "RHipJoint"
        ]
    );
    assert_eq!(skeleton.joints.len(), 31 + 7);
    let parent = |name: &str| {
        let joint = &skeleton.joints[skeleton.joint_index(name).unwrap()];
        joint.parent.map(|p| skeleton.joints[p].name.as_str())
    };
    assert_eq!(parent("Hips"), None);
    assert_eq!(parent("LeftUpLeg"), Some("LHipJoint"));
    assert_eq!(parent("LowerBack"), Some("Hips"));
    assert_eq!(parent("LeftShoulder"), Some("Spine1"));
    assert_eq!(parent("RightShoulder"), Some("Spine1"));
    assert_eq!(parent("LThumb"), Some("LeftHand"));
    assert_eq!(parent("LeftHandIndex1"), Some("LeftFingerBase"));
    assert_eq!(parent("Head_end"), Some("Head"));

    // Offsets in metres.
    let rest = |name: &str| skeleton.joints[skeleton.joint_index(name).unwrap()].rest;
    assert!(
        rest("LeftLeg")
            .translation
            .abs_diff_eq(Vec3::new(0.024, -0.067, 0.0), 1e-7)
    );
    // The legs, splayed at zero rotation, stand straight down at rest, with the feet turned
    // back so the toes point forward as before; nothing else turns.
    let legs = ["UpLeg", "Leg", "Foot"];
    for joint in &skeleton.joints {
        let leg = legs
            .iter()
            .any(|l| joint.name == format!("Left{l}") || joint.name == format!("Right{l}"));
        assert_eq!(
            joint.rest.rotation == Quat::IDENTITY,
            !leg,
            "{}",
            joint.name
        );
    }
    let at_rest = |name: &str| position(skeleton, None, name);
    for side in ["Left", "Right"] {
        let (hip, ankle) = (
            at_rest(&format!("{side}UpLeg")),
            at_rest(&format!("{side}Foot")),
        );
        assert!((hip.x - ankle.x).abs() < 1e-6 && (hip.z - ankle.z).abs() < 1e-6);
        let toes = at_rest(&format!("{side}ToeBase_end")) - ankle;
        assert!(toes.z > 0.03 && toes.y.abs() < 0.0041, "{toes}");
    }
    // And the hips raised so that standing pose is on the ground: 1.8 cm down to the hip
    // socket, then the thigh, the shin and 0.4 cm of foot.
    let standing = 0.018 + 0.024f32.hypot(0.067) + 0.025f32.hypot(0.07) + 0.004;
    assert!(
        rest("Hips")
            .translation
            .abs_diff_eq(Vec3::new(0.0, standing, 0.0), 1e-6),
        "{}",
        rest("Hips").translation
    );
    let lowest = skeleton
        .global_poses(&skeleton.rest_pose())
        .iter()
        .map(|m| m.w_axis.y)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 1e-6);

    // One clip at the file's 120 frames a second, named after the file.
    assert_eq!(model.animations.len(), 1);
    let clip = &model.animations[0];
    assert_eq!(clip.name, "cmu_style");
    for channel in &clip.channels {
        assert_eq!(channel.times.len(), 3);
        assert!((channel.times[1] - 0.008_333_3).abs() < 1e-7);
        assert!((1.0 / channel.times[1] - 120.0).abs() < 0.01);
    }
    assert!((clip.duration - 2.0 * 0.008_333_3).abs() < 1e-7);

    // Each joint in its own order: the root ZYX with its three positions first, the left leg
    // ZXY, the right leg ZYX, the left arm XYZ and the head YXZ.
    let mut pose = skeleton.rest_pose();
    clip.sample(clip.channels[0].times[1], &mut pose);
    let at = |name: &str| pose[skeleton.joint_index(name).unwrap()];
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    // The root's keys in metres, moved down by the floor: the lowest point the take reaches,
    // the third frame's toe tips, with the knees bent back, 2.1 mm under the file's zero.
    let floor = bvh::parse(&std::fs::read_to_string(fixture()).unwrap())
        .unwrap()
        .floor()
        .unwrap() as f32;
    assert!((floor + 0.207).abs() < 0.001, "{floor}");
    assert!(
        at("Hips")
            .translation
            .abs_diff_eq(Vec3::new(0.01, 0.185 - floor * 0.01, -0.02), 1e-6),
        "{}",
        at("Hips").translation
    );
    let expected = [
        ("Hips", euler(&[(z, 5.0), (y, -10.0), (x, 3.0)])),
        ("LeftUpLeg", euler(&[(z, 10.0), (x, -20.0), (y, 30.0)])),
        ("RightUpLeg", euler(&[(z, 10.0), (y, -20.0), (x, 30.0)])),
        ("LeftArm", euler(&[(x, 15.0), (y, 25.0), (z, -35.0)])),
        ("Head", euler(&[(y, 40.0), (x, -12.0)])),
        ("LeftLeg", Quat::IDENTITY),
    ];
    for (name, rotation) in expected {
        assert!(
            same_rotation(at(name).rotation, rotation),
            "{name}: {} against {rotation}",
            at(name).rotation
        );
    }
    // The left and right thighs were given the same numbers in different orders, and turn
    // differently for it.
    assert!(!same_rotation(
        at("LeftUpLeg").rotation,
        at("RightUpLeg").rotation
    ));
    // Joints that never turn carry no channel.
    let lhip = skeleton.joint_index("LHipJoint").unwrap();
    assert!(clip.channels.iter().all(|c| c.joint != lhip));

    // 27.2 file units tall, which in centimetres is too short for a person: the warning
    // says which scale to try, and with the CMU one it says nothing.
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("0.27 m") && w.contains("5.644")),
        "{warnings:?}"
    );
    let cmu = ImportSettings {
        scale: 5.644,
        ..Default::default()
    };
    let (scaled, warnings) = read(&fixture(), &cmu);
    assert!(warnings.is_empty(), "{warnings:?}");
    let root = scaled.skeleton.unwrap().root;
    assert!(
        root.transform_vector3(Vec3::Y)
            .abs_diff_eq(Vec3::new(0.0, 5.644, 0.0), 1e-5)
    );
}

#[test]
fn an_import_writes_a_skeleton_and_clip_the_engine_loads() {
    let dir = scratch("import");
    let imported = ackee_import::import(&ImportRequest::new(fixture(), dir.join("anims"))).unwrap();
    assert_eq!(imported.model_path, dir.join("anims/cmu_style.glb"));
    let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
    let skeleton = loaded.skeleton.as_ref().expect("the skeleton survives");
    let original = imported.model.skeleton.as_ref().unwrap();
    assert_eq!(skeleton.joints.len(), original.joints.len());
    for (a, b) in skeleton.joints.iter().zip(&original.joints) {
        assert_eq!((&a.name, a.parent), (&b.name, b.parent));
        assert!(a.rest.translation.abs_diff_eq(b.rest.translation, 1e-6));
    }
    assert_eq!(loaded.animations.len(), 1);
    assert_eq!(loaded.animations[0].name, "cmu_style");
    assert!(loaded.primitives.is_empty());

    let settings_path = ModelSettings::path_for(&imported.model_path);
    let settings = ModelSettings::parse(
        &std::fs::read_to_string(&settings_path).unwrap(),
        &settings_path,
    )
    .unwrap();
    let recorded = settings.import.unwrap();
    assert!(
        recorded.source.ends_with("cmu_style.bvh"),
        "{}",
        recorded.source
    );
    // And again from what the settings file records, to the same bytes.
    let first = std::fs::read(&imported.model_path).unwrap();
    ackee_import::reimport(&imported.model_path).unwrap();
    assert_eq!(std::fs::read(&imported.model_path).unwrap(), first);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_malformed_file_is_refused_with_its_line() {
    let dir = scratch("malformed");
    let text = std::fs::read_to_string(fixture()).unwrap();
    let cases = [
        // A channel that is not one, on the left thigh's CHANNELS line.
        (
            text.replacen(
                "CHANNELS 3 Zrotation Xrotation Yrotation",
                "CHANNELS 3 Zrotation Xrotaton Yrotation",
                1,
            ),
            13,
            "`Xrotaton` is not a channel",
        ),
        // A frame short of a value.
        (
            {
                let mut lines: Vec<&str> = text.lines().collect();
                let last = lines.len() - 1;
                let short = lines[last].rsplit_once(' ').unwrap().0.to_owned();
                lines[last] = &short;
                lines.join("\n")
            },
            190,
            "frame 3 has 95 values, and the hierarchy has 96 channels",
        ),
    ];
    for (index, (text, line, message)) in cases.into_iter().enumerate() {
        let path = dir.join(format!("broken{index}.bvh"));
        std::fs::write(&path, text).unwrap();
        let error = ackee_import::read_source(&path, &ImportSettings::default())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("line {line}: {message}")),
            "{error}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A take on the fixture's skeleton: two squats over two seconds, the thighs forward, the
/// knees back twice as far and the ankles back to flat, while the hips turn from side to side,
/// drift sideways and the arms come down — and the hips' height set every frame so the lowest
/// point of the body is on a floor `floor` file units up.
fn squats(floor: f64, frames: usize) -> String {
    let text = std::fs::read_to_string(fixture()).unwrap();
    let hierarchy = &text[..text.find("MOTION").unwrap()];
    let shape = bvh::parse(&text).unwrap();
    let frame_time = 1.0 / 60.0;
    let slot = |joint: &str, channel: ChannelKind| -> usize {
        let mut slot = 0;
        for j in &shape.joints {
            if j.name == joint {
                return slot + j.channels.iter().position(|c| *c == channel).unwrap();
            }
            slot += j.channels.len();
        }
        panic!("no joint {joint}");
    };
    use ChannelKind::{Position, Rotation};
    use bvh::Axis::{X, Y, Z};
    let mut rows = Vec::new();
    for frame in 0..frames {
        let t = frame as f64 * frame_time;
        let phase = std::f64::consts::TAU * t;
        let bend = 30.0 * (1.0 - phase.cos()) / 2.0;
        let mut values = vec![0.0; shape.channel_count()];
        values[slot("Hips", Position(X))] = 3.0 * t;
        values[slot("Hips", Rotation(Y))] = 15.0 * (phase / 2.0).sin();
        values[slot("Spine", Rotation(X))] = 5.0 * phase.sin();
        // The skeleton's thighs are splayed at zero rotation, as the CMU database's are, and its
        // takes turn them in again; so does this one, and turns the feet back out to flat.
        let splay = (2.4f64 / 6.7).atan().to_degrees();
        for (side, sign) in [("Left", 1.0), ("Right", -1.0)] {
            values[slot(&format!("{side}UpLeg"), Rotation(Z))] = -splay * sign;
            values[slot(&format!("{side}UpLeg"), Rotation(X))] = -bend;
            values[slot(&format!("{side}Leg"), Rotation(X))] = 2.0 * bend;
            values[slot(&format!("{side}Foot"), Rotation(Z))] = splay * sign;
            values[slot(&format!("{side}Foot"), Rotation(X))] = -bend;
        }
        values[slot("LeftArm", Rotation(Z))] = -40.0 * (phase / 2.0).sin().abs();
        values[slot("RightArm", Rotation(Z))] = 40.0 * (phase / 2.0).sin().abs();
        // With the hips at zero, where is the lowest point?
        let probe = Bvh {
            joints: shape.joints.clone(),
            frame_time,
            frames: vec![values.clone()],
            extra_frames: 0,
        };
        let lowest = probe
            .positions(&probe.local_poses(&values))
            .iter()
            .map(|p| p.y)
            .fold(f64::INFINITY, f64::min);
        values[slot("Hips", Position(Y))] = floor - lowest;
        rows.push(
            values
                .iter()
                .map(|v| format!("{v:.6}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    format!(
        "{hierarchy}MOTION\r\nFrames: {frames}\r\nFrame Time: {frame_time:.7}\r\n{}\r\n",
        rows.join("\r\n")
    )
}

fn position(skeleton: &Skeleton, clip: Option<(&AnimationClip, f32)>, joint: &str) -> Vec3 {
    let mut pose = skeleton.rest_pose();
    if let Some((clip, time)) = clip {
        clip.sample(time, &mut pose);
    }
    let index = skeleton.joint_index(joint).unwrap();
    skeleton.global_poses(&pose)[index].transform_point3(Vec3::ZERO)
}

#[test]
fn a_cmu_clip_retargets_onto_a_makehuman_character_with_its_feet_on_the_ground() {
    let dir = scratch("retarget");
    let path = dir.join("squats.bvh");
    std::fs::write(&path, squats(3.0, 121)).unwrap();
    let (model, _) = read(&path, &ImportSettings::default());
    let source = model.skeleton.unwrap();
    let clip = &model.animations[0];
    assert!((clip.duration - 2.0).abs() < 1e-4);

    // The take was captured on a floor 3 cm up, which the import makes the ground: the lowest
    // point of every frame is at y = 0.
    for frame in 0..=120 {
        let time = frame as f32 / 60.0;
        let mut pose = source.rest_pose();
        clip.sample(time, &mut pose);
        let lowest = source
            .global_poses(&pose)
            .iter()
            .map(|m| m.w_axis.y)
            .fold(f32::INFINITY, f32::min);
        assert!(lowest.abs() < 1e-4, "{lowest} at {time}");
    }

    let profile = RetargetProfile::detect(&source);
    for (role, joint) in [
        ("hips", "Hips"),
        ("spine", "LowerBack"),
        ("chest", "Spine"),
        ("upperChest", "Spine1"),
        ("leftUpperLeg", "LeftUpLeg"),
        ("rightLowerLeg", "RightLeg"),
        ("leftFoot", "LeftFoot"),
        ("rightToes", "RightToeBase"),
        ("leftHand", "LeftHand"),
        ("leftMiddleProximal", "LeftFingerBase"),
        ("rightThumbProximal", "RThumb"),
    ] {
        assert_eq!(
            profile.roles.get(role).map(String::as_str),
            Some(joint),
            "{role}"
        );
    }

    // Ada, the portrait sample's MakeHuman character, with the profile she ships with.
    let assets = workspace().join("samples/portrait_assets");
    let ada = ackee_asset::load_gltf(assets.join("Ada.glb")).unwrap();
    let target = ada.skeleton.unwrap();
    let profile_path = assets.join("Ada.retarget.ron");
    let target_profile = RetargetProfile::parse(
        &std::fs::read_to_string(&profile_path).unwrap(),
        &profile_path,
    )
    .unwrap();
    let baked = retarget_clip(clip, (&source, &profile), (&target, &target_profile), 60.0)
        .expect("the skeletons share roles");

    let feet = [
        &target_profile.roles["leftFoot"],
        &target_profile.roles["rightFoot"],
    ];
    let hips = &target_profile.roles["hips"];
    let rest_feet = feet.map(|foot| position(&target, None, foot).y);
    let rest_hips = position(&target, None, hips);
    let (mut deepest, mut worst) = (0.0f32, 0.0f32);
    for frame in 0..=120 {
        let time = frame as f32 / 60.0;
        let lifts: Vec<f32> = feet
            .iter()
            .zip(rest_feet)
            .map(|(foot, rest)| position(&target, Some((&baked, time)), foot).y - rest)
            .collect();
        // The lower foot is where it stands at rest, on the ground: not sunk into it and
        // not floating over it.
        let lower = lifts.iter().copied().fold(f32::INFINITY, f32::min);
        worst = worst.max(lower.abs());
        let hips_now = position(&target, Some((&baked, time)), hips);
        deepest = deepest.max(rest_hips.y - hips_now.y);
    }
    assert!(worst < 0.01, "a foot is {worst} m off the ground");
    // The squats happened: her hips went well down.
    assert!(deepest > 0.08, "the hips only dropped {deepest} m");
    // And she drifted the way the take did, along +X.
    let end = position(&target, Some((&baked, 2.0)), hips);
    assert!(end.x - rest_hips.x > 0.02, "{}", end - rest_hips);
    let _ = std::fs::remove_dir_all(&dir);
}
