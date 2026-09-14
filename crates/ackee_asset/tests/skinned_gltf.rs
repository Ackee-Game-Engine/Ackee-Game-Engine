//! Imports the demo's skinned, animated robot (`samples/demo_assets/models/robot.gltf`).

use std::path::PathBuf;

use ackee_asset::load_gltf;
use glam::Vec3;

#[test]
fn imports_skeleton_skin_and_clips() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_assets/models/robot.gltf");
    let model = load_gltf(&path).unwrap();

    let skeleton = model.skeleton.as_ref().expect("the robot is skinned");
    assert_eq!(skeleton.joints.len(), 11);
    let hips = skeleton.joint_index("hips").unwrap();
    let shin = skeleton.joint_index("shin.L").unwrap();
    assert_eq!(skeleton.joints[hips].parent, None);
    assert_eq!(
        skeleton.joints[shin].parent,
        skeleton.joint_index("thigh.L")
    );

    let names: Vec<&str> = model.animations.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Idle", "Walk", "Wave", "GetUpFront", "GetUpBack"]);
    let walk = &model.animations[1];
    assert!((walk.duration - 0.8).abs() < 1e-5);

    assert_eq!(model.primitives.len(), 1);
    let mesh = &model.primitives[0].mesh;
    assert!(mesh.is_skinned());
    assert_eq!(mesh.weights.len(), mesh.positions.len());
    assert!(
        mesh.joints
            .iter()
            .all(|j| (j[0] as usize) < skeleton.joints.len())
    );
    let top = mesh.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let bottom = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    assert!((top - 0.9).abs() < 1e-5 && (bottom + 0.9).abs() < 1e-5);

    // The bind pose leaves vertices where they are.
    for matrix in skeleton.palette(&skeleton.rest_pose()) {
        assert!(matrix.abs_diff_eq(glam::Mat4::IDENTITY, 1e-5), "{matrix}");
    }

    // At the start of Walk the left leg swings forward (-Z): the left foot moves forward and up.
    let foot = mesh
        .positions
        .iter()
        .zip(&mesh.joints)
        .filter(|(_, j)| j[0] as usize == shin)
        .map(|(p, _)| Vec3::from(*p))
        .fold(Vec3::ZERO, |sum, p| sum + p)
        / mesh.joints.iter().filter(|j| j[0] as usize == shin).count() as f32;
    let mut pose = skeleton.rest_pose();
    walk.sample(0.0, &mut pose);
    let moved = skeleton.palette(&pose)[shin].transform_point3(foot);
    assert!(moved.z < foot.z - 0.1, "foot forward: {foot} -> {moved}");
    assert!(moved.y > foot.y, "foot raised: {foot} -> {moved}");
}
