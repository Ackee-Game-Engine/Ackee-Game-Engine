//! FBX through ufbx: static, skinned and named fixtures in both encodings, units and axes,
//! and the studio naming conventions.

mod fbx_support;

use std::path::{Path, PathBuf};

use ackee_asset::animation::JointPose;
use ackee_asset::{AlphaMode, ModelData};
use ackee_import::{ImportRequest, ModelSettings, ShapeDesc};
use fbx_support::*;
use glam::{Mat4, Quat, Vec3};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-fbx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings_of(model: &Path) -> ModelSettings {
    let path = ModelSettings::path_for(model);
    ModelSettings::parse(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

/// Every vertex of the model in its frame, rounded so two imports can be compared.
fn world_positions(model: &ModelData) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = model
        .primitives
        .iter()
        .flat_map(|primitive| {
            let transform = Mat4::from_cols_array_2d(&primitive.transform);
            primitive.mesh.positions.iter().map(move |&p| {
                transform
                    .transform_point3(p.into())
                    .to_array()
                    .map(|c| (c * 1e4).round() as i64)
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A crate: a box on a node that is moved and turned, with a Phong and a Lambert material.
/// Written in the axes and units asked for, from the same metre, Y-up shape.
fn crate_document(axes: Axes) -> Document {
    // Metres, Y up, facing +Z, into the file's axes: (right, up, front) goes to
    // (right, -front, up) for a Z-up, -Y-front file, times its units.
    let z_up = axes.up == 2;
    let units = 100.0 / axes.unit_scale;
    let convert = |p: [f64; 3]| -> [f64; 3] {
        let p = p.map(|c| c * units);
        if z_up { [p[0], -p[2], p[1]] } else { p }
    };
    let mut b = Builder::new(axes);
    let rotation = if z_up {
        [0.0, 0.0, 30.0]
    } else {
        [0.0, 30.0, 0.0]
    };
    let node = b.model("Crate", "Mesh", 0, convert([1.0, 2.0, 3.0]), rotation);
    let (positions, quads) = box_mesh([-0.5, 0.0, -0.25], [0.5, 1.0, 0.25]);
    let positions: Vec<[f64; 3]> = positions.into_iter().map(convert).collect();
    b.geometry(
        node,
        "Crate",
        &positions,
        &quads,
        &QUAD_UVS,
        &[0, 0, 0, 1, 1, 1],
    );
    b.material(node, "Painted", "phong", [0.8, 0.1, 0.1]);
    b.material(node, "Wood", "lambert", [0.5, 0.4, 0.3]);
    b.document(6)
}

#[test]
fn a_static_mesh_in_both_encodings() {
    let dir = scratch("static");
    let mut outputs = Vec::new();
    for (encoding, bytes) in encodings(&crate_document(METRES_Y_UP)) {
        let source = dir.join(format!("crate_{encoding}.fbx"));
        std::fs::write(&source, bytes).unwrap();
        let imported =
            ackee_import::import(&ImportRequest::new(&source, dir.join(encoding))).unwrap();
        let model = &imported.model;
        assert_eq!(
            model.primitives.len(),
            2,
            "{encoding}: one primitive per material"
        );
        let triangles: usize = model
            .primitives
            .iter()
            .map(|p| p.mesh.indices.len() / 3)
            .sum();
        assert_eq!(triangles, 12, "{encoding}");
        assert_eq!(model.materials.len(), 2);
        let painted = &model.materials[0];
        assert_eq!(painted.name.as_deref(), Some("Painted"));
        assert_eq!(painted.metallic_factor, 0.0);
        assert!((painted.base_color_factor[0] - 0.8).abs() < 1e-5);
        assert!(painted.roughness_factor < 1.0 && painted.roughness_factor > 0.05);
        assert_eq!(painted.alpha_mode, AlphaMode::Opaque);
        assert_eq!(
            model.materials[1].roughness_factor, 1.0,
            "Lambert is fully rough"
        );
        assert!(
            imported.warnings.iter().any(|w| w.contains("Phong")),
            "{:?}",
            imported.warnings
        );
        // Normals, UVs flipped to a top-left origin, and tangents built from them.
        let mesh = &model.primitives[0].mesh;
        assert_eq!(mesh.normals.len(), mesh.positions.len());
        assert_eq!(mesh.tangents.len(), mesh.positions.len());
        assert!(mesh.uvs.contains(&[0.0, 1.0]));
        assert!(mesh.uvs.iter().all(|uv| uv[0] >= 0.0 && uv[1] <= 1.0));
        // The written model loads as the engine loads it.
        let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
        assert_eq!(loaded.primitives.len(), 2);
        outputs.push(std::fs::read(&imported.model_path).unwrap());
    }
    assert_eq!(
        outputs[0], outputs[1],
        "ASCII and binary import to the same bytes"
    );
}

#[test]
fn centimetres_z_up_arrive_as_metres_y_up() {
    let dir = scratch("twin");
    let mut positions = Vec::new();
    for (label, axes) in [("metres", METRES_Y_UP), ("centimetres", CENTIMETRES_Z_UP)] {
        for (encoding, bytes) in encodings(&crate_document(axes)) {
            let source = dir.join(format!("{label}_{encoding}.fbx"));
            std::fs::write(&source, bytes).unwrap();
            let imported = ackee_import::import(&ImportRequest::new(
                &source,
                dir.join(format!("{label}_{encoding}")),
            ))
            .unwrap();
            positions.push((
                format!("{label} {encoding}"),
                world_positions(&imported.model),
            ));
        }
    }
    // The twin's box, placed by hand: turned 30 degrees about Y and moved to (1, 2, 3).
    let place = Mat4::from_rotation_translation(
        Quat::from_rotation_y(30f32.to_radians()),
        Vec3::new(1.0, 2.0, 3.0),
    );
    let (corners, _) = box_mesh([-0.5, 0.0, -0.25], [0.5, 1.0, 0.25]);
    let mut expected: Vec<[i64; 3]> = corners
        .iter()
        .map(|c| {
            place
                .transform_point3(Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32))
                .to_array()
                .map(|v| (v * 1e4).round() as i64)
        })
        .collect();
    expected.sort();
    for (label, got) in &positions {
        assert_eq!(got.len(), 8, "{label}");
        for (a, b) in got.iter().zip(&expected) {
            for k in 0..3 {
                assert!(
                    (a[k] - b[k]).abs() <= 2,
                    "{label}: {got:?} against {expected:?}"
                );
            }
        }
    }
}

/// A column of three rings over two bones, a blend shape on its top ring, two animation
/// stacks, a socket on the upper bone and one on the scene.
fn skinned_document() -> Document {
    let mut b = Builder::new(METRES_Y_UP);
    let armature = b.model("Armature", "Null", 0, [0.0; 3], [0.0; 3]);
    let root = b.model("Root", "LimbNode", armature, [0.0; 3], [0.0; 3]);
    let top = b.model("Top", "LimbNode", root, [0.0, 1.0, 0.0], [0.0; 3]);
    b.model("SOCKET_Tip", "Null", top, [0.0, 1.0, 0.0], [0.0; 3]);
    b.model("SOCKET_Base", "Null", 0, [0.0, 0.0, 0.5], [0.0; 3]);

    let body = b.model("Body", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let mut positions = Vec::new();
    for y in [0.0, 1.0, 2.0] {
        for (x, z) in [(-0.1, -0.1), (0.1, -0.1), (0.1, 0.1), (-0.1, 0.1)] {
            positions.push([x, y, z]);
        }
    }
    let mut quads: Vec<Vec<i32>> = Vec::new();
    for ring in 0..2 {
        for side in 0..4 {
            let a = ring * 4 + side;
            let b = ring * 4 + (side + 1) % 4;
            quads.push(vec![a, b, b + 4, a + 4]);
        }
    }
    quads.push(vec![0, 3, 2, 1]);
    quads.push(vec![8, 9, 10, 11]);
    let geometry = b.geometry(body, "Body", &positions, &quads, &QUAD_UVS, &[0; 10]);
    b.material(body, "Skin", "phong", [0.9, 0.7, 0.6]);
    b.skin(
        geometry,
        &[
            (
                root,
                translation([0.0; 3]),
                (0..8).collect(),
                vec![1.0, 1.0, 1.0, 1.0, 0.5, 0.5, 0.5, 0.5],
            ),
            (
                top,
                translation([0.0, 1.0, 0.0]),
                (4..12).collect(),
                vec![0.5, 0.5, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0],
            ),
        ],
    );
    let smile = b.blend_shape(geometry, "Smile", &[8, 9, 10, 11], &[[0.5, 0.0, 0.0]; 4]);

    let bend = b.stack("Bend", 1.0);
    b.curves(
        bend,
        top,
        "Lcl Rotation",
        &["X", "Y", "Z"],
        &[(0.0, vec![0.0, 0.0, 0.0]), (1.0, vec![0.0, 0.0, 90.0])],
    );
    let wave = b.stack("Wave", 2.0);
    b.curves(
        wave,
        root,
        "Lcl Translation",
        &["X", "Y", "Z"],
        &[(0.0, vec![0.0, 0.0, 0.0]), (2.0, vec![1.0, 0.0, 0.0])],
    );
    b.curves(
        wave,
        smile,
        "DeformPercent",
        &["DeformPercent"],
        &[(0.0, vec![0.0]), (2.0, vec![100.0])],
    );
    b.document(6)
}

#[test]
fn a_skinned_mesh_with_a_blend_shape_and_two_stacks() {
    let dir = scratch("skinned");
    let mut outputs = Vec::new();
    for (encoding, bytes) in encodings(&skinned_document()) {
        let source = dir.join(format!("column_{encoding}.fbx"));
        std::fs::write(&source, bytes).unwrap();
        let imported =
            ackee_import::import(&ImportRequest::new(&source, dir.join(encoding))).unwrap();
        let model = &imported.model;
        let skeleton = model
            .skeleton
            .as_ref()
            .expect("a skinned model has a skeleton");
        let names: Vec<&str> = skeleton.joints.iter().map(|j| j.name.as_str()).collect();
        assert_eq!(names, ["Root", "Top", "SOCKET_Tip"], "{encoding}");
        assert_eq!(skeleton.joints[1].parent, Some(0));
        assert_eq!(
            skeleton.joints[2].parent,
            Some(1),
            "the socket rides on its bone"
        );

        let mesh = &model.primitives[0].mesh;
        assert!(mesh.is_skinned());
        assert_eq!(mesh.max_influences(), 2);
        for (joints, weights) in mesh.joints.iter().zip(&mesh.weights) {
            let total: f32 = weights.iter().sum();
            assert!((total - 1.0).abs() < 1e-5);
            // Sorted, heaviest first.
            assert!(weights[0] >= weights[1], "{joints:?} {weights:?}");
        }
        // The rest pose skins every vertex to where it was bound.
        let palette = skeleton.palette(&skeleton.rest_pose());
        for (i, p) in mesh.positions.iter().enumerate() {
            let mut skinned = Vec3::ZERO;
            for k in 0..4 {
                let m = palette[mesh.joints[i][k] as usize];
                skinned += m.transform_point3(Vec3::from(*p)) * mesh.weights[i][k];
            }
            assert!(skinned.abs_diff_eq(Vec3::from(*p), 1e-4), "{skinned} {p:?}");
        }

        assert_eq!(model.morph_names, ["Smile"]);
        let smile = &mesh.morph_targets[0];
        assert!(!smile.indices.is_empty());
        for (&vertex, delta) in smile.indices.iter().zip(&smile.positions) {
            assert!((mesh.positions[vertex as usize][1] - 2.0).abs() < 1e-5);
            assert!(Vec3::from(*delta).abs_diff_eq(Vec3::new(0.5, 0.0, 0.0), 1e-5));
        }

        let clips: Vec<&str> = model.animations.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(clips, ["Bend", "Wave"]);
        let bend = &model.animations[0];
        assert!((bend.duration - 1.0).abs() < 1e-3, "{}", bend.duration);
        let mut poses: Vec<JointPose> = skeleton.rest_pose();
        bend.sample(1.0, &mut poses);
        let quarter = Quat::from_rotation_z(90f32.to_radians());
        assert!(
            poses[1].rotation.dot(quarter).abs() > 0.9999,
            "{:?}",
            poses[1].rotation
        );
        bend.sample(0.5, &mut poses);
        let eighth = Quat::from_rotation_z(45f32.to_radians());
        assert!(
            poses[1].rotation.dot(eighth).abs() > 0.999,
            "{:?}",
            poses[1].rotation
        );
        let wave = &model.animations[1];
        let mut poses = skeleton.rest_pose();
        wave.sample(2.0, &mut poses);
        assert!((poses[0].translation.x - 1.0).abs() < 1e-4);
        let weight = wave.morph_channels[0].sample(1.0).unwrap();
        assert!((weight - 0.5).abs() < 1e-3, "{weight}");

        // The socket off the skeleton is in the settings, its prefix gone.
        let settings = settings_of(&imported.model_path);
        assert_eq!(settings.sockets.len(), 1);
        assert_eq!(settings.sockets[0].name, "Base");
        assert_eq!(settings.sockets[0].translation, [0.0, 0.0, 0.5]);

        let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
        assert_eq!(loaded.skeleton.unwrap().joints.len(), 3);
        assert_eq!(loaded.animations.len(), 2);
        assert_eq!(loaded.morph_names, ["Smile"]);
        outputs.push(std::fs::read(&imported.model_path).unwrap());
    }
    assert_eq!(
        outputs[0], outputs[1],
        "ASCII and binary import to the same bytes"
    );
}

/// Unreal's naming conventions: a rock with two levels, a hull, a turned box, a sphere and a
/// socket.
fn named_document() -> Document {
    let mut b = Builder::new(METRES_Y_UP);
    let lod0 = b.model("Rock_LOD0", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let (positions, quads) = box_mesh([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]);
    b.geometry(lod0, "Rock_LOD0", &positions, &quads, &QUAD_UVS, &[0; 6]);
    b.material(lod0, "Stone", "lambert", [0.5, 0.5, 0.5]);

    let lod1 = b.model("Rock_LOD1", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let pyramid = [
        [-1.0, 0.0, -1.0],
        [1.0, 0.0, -1.0],
        [1.0, 0.0, 1.0],
        [-1.0, 0.0, 1.0],
        [0.0, 2.0, 0.0],
    ];
    let faces = vec![
        vec![0, 1, 2, 3],
        vec![0, 4, 1],
        vec![1, 4, 2],
        vec![2, 4, 3],
        vec![3, 4, 0],
    ];
    b.geometry(lod1, "Rock_LOD1", &pyramid, &faces, &QUAD_UVS, &[0; 5]);
    b.material(lod1, "Stone", "lambert", [0.5, 0.5, 0.5]);

    let hull = b.model("UCX_Rock_00", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let (positions, quads) = box_mesh([-1.1, 0.0, -1.1], [1.1, 2.2, 1.1]);
    b.geometry(hull, "UCX_Rock_00", &positions, &quads, &QUAD_UVS, &[0; 6]);

    let boxed = b.model("UBX_Rock_01", "Mesh", 0, [2.5, 0.5, 1.0], [0.0, 30.0, 0.0]);
    let (positions, quads) = box_mesh([-0.5, -0.5, -1.0], [0.5, 0.5, 1.0]);
    b.geometry(boxed, "UBX_Rock_01", &positions, &quads, &QUAD_UVS, &[0; 6]);

    let ball = b.model("USP_Rock_02", "Mesh", 0, [0.0, 3.0, 0.0], [0.0; 3]);
    let octahedron = [
        [0.5, 0.0, 0.0],
        [-0.5, 0.0, 0.0],
        [0.0, 0.5, 0.0],
        [0.0, -0.5, 0.0],
        [0.0, 0.0, 0.5],
        [0.0, 0.0, -0.5],
    ];
    let faces = vec![
        vec![0, 2, 4],
        vec![4, 2, 1],
        vec![1, 2, 5],
        vec![5, 2, 0],
        vec![4, 3, 0],
        vec![1, 3, 4],
        vec![5, 3, 1],
        vec![0, 3, 5],
    ];
    b.geometry(ball, "USP_Rock_02", &octahedron, &faces, &QUAD_UVS, &[0; 8]);

    b.model("SOCKET_Top", "Null", 0, [0.0, 2.0, 0.0], [0.0; 3]);
    b.document(6)
}

#[test]
fn a_named_set_becomes_levels_colliders_and_sockets() {
    let dir = scratch("named");
    let mut outputs = Vec::new();
    for (encoding, bytes) in encodings(&named_document()) {
        let source = dir.join(format!("rock_{encoding}.fbx"));
        std::fs::write(&source, bytes).unwrap();
        let mut request = ImportRequest::new(&source, dir.join(encoding));
        request.name = Some("rock".into());
        let imported = ackee_import::import(&request).unwrap();
        let into = dir.join(encoding);

        // Only level 0 is drawn.
        let names: Vec<_> = imported
            .model
            .primitives
            .iter()
            .map(|p| p.name.clone().unwrap())
            .collect();
        assert_eq!(names, ["Rock_LOD0"], "{encoding}");
        let written: Vec<_> = imported
            .written
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            written,
            [
                "rock.glb",
                "rock_LOD1.glb",
                "rock_UCX0.glb",
                "rock.glb.model.ron"
            ]
        );

        let settings = settings_of(&imported.model_path);
        assert_eq!(settings.lods.len(), 2);
        assert_eq!(settings.lods[0].model, None);
        assert_eq!(settings.lods[0].screen_size, 0.5);
        assert_eq!(settings.lods[1].model.as_deref(), Some("rock_LOD1.glb"));
        assert!(settings.lods.iter().all(|l| l.imported));
        let expected = 0.5 * (6.0f32 / 12.0).sqrt();
        assert!((settings.lods[1].screen_size - expected).abs() < 1e-5);
        let level = ackee_asset::load_gltf(into.join("rock_LOD1.glb")).unwrap();
        assert_eq!(level.primitives[0].mesh.indices.len(), 18);

        assert_eq!(settings.colliders.len(), 3);
        assert_eq!(
            settings.colliders[0].shape,
            ShapeDesc::ConvexHull {
                mesh: "rock_UCX0.glb".into()
            }
        );
        let hull = ackee_asset::load_gltf(into.join("rock_UCX0.glb")).unwrap();
        assert_eq!(hull.primitives.len(), 1);
        let top = hull.primitives[0]
            .mesh
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max);
        assert!((top - 2.2).abs() < 1e-5);

        let ShapeDesc::Cuboid { half_extents } = settings.colliders[1].shape else {
            panic!("{:?}", settings.colliders[1].shape);
        };
        let mut halves = half_extents;
        halves.sort_by(f32::total_cmp);
        assert!(Vec3::from(halves).abs_diff_eq(Vec3::new(0.5, 0.5, 1.0), 1e-4));
        assert!(
            Vec3::from(settings.colliders[1].translation)
                .abs_diff_eq(Vec3::new(2.5, 0.5, 1.0), 1e-4)
        );
        let turned = Quat::from_array(settings.colliders[1].rotation);
        // The box's frame is turned 30 degrees about Y, give or take a quarter turn.
        let angle = turned.angle_between(Quat::from_rotation_y(30f32.to_radians()));
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!(
            (angle % quarter).min(quarter - angle % quarter) < 1e-3,
            "{turned}"
        );
        assert!(
            matches!(settings.colliders[2].shape, ShapeDesc::Ball { radius } if (radius - 0.5).abs() < 1e-5)
        );
        assert!(
            Vec3::from(settings.colliders[2].translation)
                .abs_diff_eq(Vec3::new(0.0, 3.0, 0.0), 1e-5)
        );

        assert_eq!(settings.sockets.len(), 1);
        assert_eq!(settings.sockets[0].name, "Top");
        assert_eq!(settings.sockets[0].translation, [0.0, 2.0, 0.0]);

        // Reimporting writes the same files again, over its own.
        let again = ackee_import::reimport(&imported.model_path).unwrap();
        assert_eq!(again.written, imported.written);
        outputs.push(
            imported
                .written
                .iter()
                .filter(|p| p.extension().is_some_and(|e| e == "glb"))
                .map(|p| std::fs::read(p).unwrap())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        outputs[0], outputs[1],
        "ASCII and binary import to the same bytes"
    );
}

#[test]
fn imports_are_byte_identical() {
    let dir = scratch("repeat");
    let source = dir.join("column.fbx");
    std::fs::write(&source, skinned_document().binary()).unwrap();
    let named = dir.join("rock.fbx");
    std::fs::write(&named, named_document().ascii()).unwrap();
    for source in [source, named] {
        let mut runs = Vec::new();
        for run in ["one", "two"] {
            let imported =
                ackee_import::import(&ImportRequest::new(&source, dir.join(run))).unwrap();
            runs.push(
                imported
                    .written
                    .iter()
                    .map(|p| (p.file_name().unwrap().to_owned(), std::fs::read(p).unwrap()))
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(runs[0], runs[1], "{}", source.display());
    }
}

#[test]
fn a_file_in_the_way_of_a_level_is_not_overwritten() {
    let dir = scratch("in-the-way");
    let source = dir.join("rock.fbx");
    std::fs::write(&source, named_document().binary()).unwrap();
    let into = dir.join("assets");
    std::fs::create_dir_all(&into).unwrap();
    std::fs::write(into.join("rock_LOD1.glb"), b"someone else's").unwrap();
    let error = ackee_import::import(&ImportRequest::new(&source, &into)).unwrap_err();
    assert!(
        matches!(&error, ackee_import::ImportError::Exists { path } if path.ends_with("rock_LOD1.glb")),
        "{error}"
    );
    assert!(
        !into.join("rock.glb").exists(),
        "nothing is written when a file is in the way"
    );
}

#[test]
fn a_broken_file_is_an_error_not_a_panic() {
    let dir = scratch("broken");
    let source = dir.join("broken.fbx");
    std::fs::write(&source, b"Kaydara FBX Binary  \0\x1a\0 nonsense").unwrap();
    let error = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap_err();
    assert!(
        matches!(error, ackee_import::ImportError::Source { .. }),
        "{error}"
    );
}

#[test]
fn a_pbr_material_with_embedded_and_external_maps() {
    let dir = scratch("pbr");
    let png = |value: u8| -> Vec<u8> {
        let path = dir.join(format!("scratch_{value}.png"));
        ackee_asset::ImageData {
            width: 2,
            height: 2,
            rgba8: [value, value, value, 255].repeat(4),
        }
        .save_png(&path)
        .unwrap();
        std::fs::read(&path).unwrap()
    };
    // The base colour is embedded; roughness and metalness sit beside the file.
    let albedo = png(180);
    std::fs::write(dir.join("rough.png"), png(40)).unwrap();
    std::fs::write(dir.join("metal.png"), png(250)).unwrap();

    let mut b = Builder::new(METRES_Y_UP);
    let node = b.model("Plate", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let (positions, quads) = box_mesh([-0.5, 0.0, -0.5], [0.5, 0.1, 0.5]);
    b.geometry(node, "Plate", &positions, &quads, &QUAD_UVS, &[0; 6]);
    let material = b.max_pbr_material(node, "Steel", [0.6, 0.6, 0.65], 0.9, 0.3);
    b.texture(
        material,
        "3dsMax|main|base_color_map",
        "albedo.png",
        Some(albedo),
    );
    b.texture(material, "3dsMax|main|roughness_map", "rough.png", None);
    b.texture(material, "3dsMax|main|metalness_map", "metal.png", None);
    let document = b.document(6);

    for (encoding, bytes) in encodings(&document) {
        let source = dir.join(format!("plate_{encoding}.fbx"));
        std::fs::write(&source, bytes).unwrap();
        let imported =
            ackee_import::import(&ImportRequest::new(&source, dir.join(encoding))).unwrap();
        assert!(
            imported.warnings.is_empty(),
            "{encoding}: {:?}",
            imported.warnings
        );
        let model = &imported.model;
        let steel = &model.materials[0];
        assert_eq!(steel.name.as_deref(), Some("Steel"));
        let base = steel.base_color_texture.expect("the embedded map");
        assert_eq!(model.images[base.image].image().pixel(0, 0)[0], 180);
        // Maps make their factors 1: the map is the value.
        assert_eq!((steel.metallic_factor, steel.roughness_factor), (1.0, 1.0));
        let packed = steel.metallic_roughness_texture.expect("the packed map");
        assert_eq!(
            model.images[packed.image].image().pixel(1, 1),
            [255, 40, 250, 255]
        );
        assert_eq!(model.images.len(), 2, "the separate maps are not carried");
    }
}

/// The test human written as an FBX: every joint a `LimbNode`, the body and the harness as
/// meshes with a cluster per joint. Only the two primitives that carry what Phase 25 is about:
/// the body's twelve influences a vertex and the harness's thousand joints.
fn human_document(model: &ModelData) -> Document {
    let skeleton = model.skeleton.as_ref().expect("the figure is rigged");
    let globals = skeleton.global_poses(&skeleton.rest_pose());
    let mut b = Builder::new(METRES_Y_UP);
    let armature = b.model("Armature", "Null", 0, [0.0; 3], [0.0; 3]);
    let mut ids: Vec<i64> = Vec::with_capacity(skeleton.joints.len());
    for joint in &skeleton.joints {
        let parent = joint.parent.map_or(armature, |p| ids[p]);
        let t = joint.rest.translation.as_dvec3().to_array();
        ids.push(b.model(&joint.name, "LimbNode", parent, t, [0.0; 3]));
    }
    for primitive in [&model.primitives[0], model.primitives.last().unwrap()] {
        let mesh = &primitive.mesh;
        let name = primitive.name.as_deref().unwrap_or("Mesh");
        let node = b.model(name, "Mesh", 0, [0.0; 3], [0.0; 3]);
        let positions: Vec<[f64; 3]> = mesh.positions.iter().map(|p| p.map(f64::from)).collect();
        let triangles: Vec<Vec<i32>> = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.iter().map(|&i| i as i32).collect())
            .collect();
        let geometry = b.geometry(
            node,
            name,
            &positions,
            &triangles,
            &QUAD_UVS,
            &vec![0; triangles.len()],
        );
        b.material(node, name, "phong", [0.8, 0.8, 0.8]);
        let mut clusters: std::collections::BTreeMap<u16, (Vec<i32>, Vec<f64>)> =
            std::collections::BTreeMap::new();
        for vertex in 0..mesh.positions.len() {
            for (joint, weight) in mesh.influences(vertex) {
                if weight > 0.0 {
                    let entry = clusters.entry(joint).or_default();
                    entry.0.push(vertex as i32);
                    entry.1.push(f64::from(weight));
                }
            }
        }
        let clusters: Vec<Cluster> = clusters
            .into_iter()
            .map(|(joint, (indices, weights))| {
                let bind = globals[usize::from(joint)]
                    .transform_point3(Vec3::ZERO)
                    .as_dvec3()
                    .to_array();
                (ids[usize::from(joint)], translation(bind), indices, weights)
            })
            .collect();
        b.skin(geometry, &clusters);
    }
    b.document(6)
}

/// A 1,024-joint human bound to twelve joints a vertex imports from FBX as it does from glTF:
/// every joint, the twelve influences, and the same pose putting every vertex where the
/// generated figure's puts it. The glTF it writes splits into skin sections when loaded.
#[test]
fn a_1024_joint_twelve_influence_human_imports_from_fbx() {
    use ackee_asset::test_human::{CORE_JOINTS, TestHumanOptions, test_human};
    let source_model = test_human(TestHumanOptions {
        joints: 1024,
        segments: 3,
        helper_harness: true,
        influences: 12,
    });
    let source_skeleton = source_model.skeleton.as_ref().unwrap();
    let mut source_pose = source_skeleton.rest_pose();
    for pose in &mut source_pose[CORE_JOINTS..] {
        pose.rotation = Quat::from_rotation_y(0.004);
    }
    let shoulder = source_skeleton.joint_index("leftShoulder").unwrap();
    source_pose[shoulder].rotation = Quat::from_rotation_z(0.8);
    let source_palette = source_skeleton.palette(&source_pose);
    let posed = |mesh: &ackee_asset::MeshData, palette: &[Mat4], vertex: usize| {
        mesh.influences(vertex)
            .iter()
            .fold(Mat4::ZERO, |m, &(j, w)| m + palette[usize::from(j)] * w)
            .transform_point3(Vec3::from(mesh.positions[vertex]))
    };
    let key = |p: [f32; 3]| p.map(|c| (c * 1e4).round() as i64);
    let mut expected = std::collections::HashMap::new();
    for primitive in [
        &source_model.primitives[0],
        source_model.primitives.last().unwrap(),
    ] {
        for vertex in 0..primitive.mesh.positions.len() {
            expected.insert(
                key(primitive.mesh.positions[vertex]),
                posed(&primitive.mesh, &source_palette, vertex),
            );
        }
    }

    let dir = scratch("human_1024");
    let source = dir.join("human.fbx");
    std::fs::write(&source, human_document(&source_model).binary()).unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap();
    let model = &imported.model;
    let skeleton = model.skeleton.as_ref().expect("rigged");
    assert!(skeleton.joints.len() >= 1024, "{}", skeleton.joints.len());
    assert_eq!(
        model
            .primitives
            .iter()
            .map(|p| p.mesh.max_influences())
            .max(),
        Some(12)
    );
    // The same pose, by joint name.
    let pose: Vec<JointPose> = skeleton
        .joints
        .iter()
        .enumerate()
        .map(
            |(i, joint)| match source_skeleton.joint_index(&joint.name) {
                Some(source) => JointPose {
                    rotation: source_pose[source].rotation,
                    ..skeleton.joints[i].rest
                },
                None => skeleton.joints[i].rest,
            },
        )
        .collect();
    let palette = skeleton.palette(&pose);
    let mut checked = 0;
    for primitive in &model.primitives {
        let transform = Mat4::from_cols_array_2d(&primitive.transform);
        for vertex in 0..primitive.mesh.positions.len() {
            let rest = transform.transform_point3(Vec3::from(primitive.mesh.positions[vertex]));
            let Some(want) = expected.get(&key(rest.to_array())) else {
                continue;
            };
            let got = posed(&primitive.mesh, &palette, vertex);
            assert!(got.abs_diff_eq(*want, 1e-3), "{got} against {want}");
            checked += 1;
        }
    }
    assert!(checked > 1000, "{checked} vertices compared");

    // What the engine loads from the import splits the harness into sections.
    let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
    assert!(
        loaded
            .primitives
            .iter()
            .any(|p| p.mesh.skin_sections.len() > 1),
        "the harness is drawn in sections on Downlevel"
    );
}
