//! Levels of detail generated at import, and the colliders an import gives a model.

use std::path::{Path, PathBuf};

use ackee_asset::animation::{Joint, JointPose, Skeleton};
use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_import::{AutoLods, ColliderImport, ImportRequest, LodDesc, ModelSettings, ShapeDesc};
use glam::{Mat4, Vec3};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-lods-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings_of(model: &Path) -> ModelSettings {
    let path = ModelSettings::path_for(model);
    ModelSettings::parse(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

/// A lumpy ball: a sphere with its radius varied, so the simplifier has curvature to weigh.
fn boulder() -> MeshData {
    let mut mesh = MeshData::sphere(1.0, 48, 24);
    for p in &mut mesh.positions {
        let v = Vec3::from(*p);
        let bump = 1.0 + 0.15 * (v.x * 5.0).sin() * (v.z * 4.0).cos();
        *p = (v * bump).to_array();
    }
    mesh
}

fn write_model(dir: &Path, name: &str, primitives: Vec<(MeshData, Mat4)>) -> PathBuf {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    for (mesh, transform) in primitives {
        model
            .primitives
            .push(Primitive::new(mesh, Some(0), transform.to_cols_array_2d()));
    }
    let path = dir.join(name);
    std::fs::write(&path, ackee_asset::export_glb(&model)).unwrap();
    path
}

fn bounds(model: &ModelData) -> (Vec3, Vec3) {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    for primitive in &model.primitives {
        let transform = Mat4::from_cols_array_2d(&primitive.transform);
        for p in &primitive.mesh.positions {
            let p = transform.transform_point3(Vec3::from(*p));
            min = min.min(p);
            max = max.max(p);
        }
    }
    (min, max)
}

fn triangles(model: &ModelData) -> usize {
    model
        .primitives
        .iter()
        .map(|p| p.mesh.indices.len() / 3)
        .sum()
}

#[test]
fn generated_levels_keep_to_their_budget_and_the_bounds() {
    let dir = scratch("generated");
    let source = write_model(&dir, "boulder.glb", vec![(boulder(), Mat4::IDENTITY)]);
    let mut request = ImportRequest::new(&source, dir.join("assets"));
    request.settings.lods = Some(AutoLods {
        count: 3,
        ratio: 0.5,
    });
    let imported = ackee_import::import(&request).unwrap();
    assert!(!imported.copied);
    let source_triangles = triangles(&imported.model);
    let (min, max) = bounds(&imported.model);

    let settings = settings_of(&imported.model_path);
    assert_eq!(settings.lods.len(), 4, "{:?}", settings.lods);
    assert_eq!(settings.lods[0].model, None);
    let mut previous = f32::INFINITY;
    for (level, entry) in settings.lods.iter().enumerate() {
        assert!(entry.imported);
        assert!(entry.screen_size < previous, "screen sizes fall");
        previous = entry.screen_size;
        if level == 0 {
            continue;
        }
        let name = format!("boulder_LOD{level}.glb");
        assert_eq!(entry.model.as_deref(), Some(name.as_str()));
        let path = dir.join("assets").join(&name);
        assert!(imported.written.contains(&path));
        let model = ackee_asset::load_gltf(&path).unwrap();
        let budget = (source_triangles as f64 * 0.5f64.powi(level as i32)).floor() as usize;
        let count = triangles(&model);
        assert!(count <= budget, "level {level}: {count} over {budget}");
        assert!(
            count > budget / 2,
            "level {level}: {count} is far under {budget}"
        );
        let (lmin, lmax) = bounds(&model);
        assert!(
            lmin.cmpge(min - 1e-5).all() && lmax.cmple(max + 1e-5).all(),
            "level {level} leaves the bounds: {lmin}..{lmax} against {min}..{max}"
        );
        // A level carries no maps of its own: it is drawn with the model's material.
        assert!(model.images.is_empty());
    }

    // The same import again writes the same bytes.
    let mut again = request.clone();
    again.into = dir.join("again");
    let second = ackee_import::import(&again).unwrap();
    for (a, b) in imported.written.iter().zip(&second.written) {
        if a.extension().is_some_and(|e| e == "glb") {
            assert_eq!(
                std::fs::read(a).unwrap(),
                std::fs::read(b).unwrap(),
                "{}",
                a.display()
            );
        }
    }
}

#[test]
fn hand_written_levels_are_kept() {
    let dir = scratch("hand");
    let source = write_model(&dir, "boulder.glb", vec![(boulder(), Mat4::IDENTITY)]);
    let into = dir.join("assets");
    std::fs::create_dir_all(&into).unwrap();
    let model_path = into.join("boulder.glb");
    let hand = vec![
        LodDesc {
            model: None,
            screen_size: 0.4,
            imported: false,
            ..Default::default()
        },
        LodDesc {
            model: Some("props/boulder_far.glb".into()),
            screen_size: 0.2,
            imported: false,
            ..Default::default()
        },
    ];
    let written = ModelSettings {
        lods: hand.clone(),
        ..Default::default()
    };
    std::fs::write(ModelSettings::path_for(&model_path), written.to_ron()).unwrap();

    let mut request = ImportRequest::new(&source, &into);
    request.settings.lods = Some(AutoLods {
        count: 2,
        ratio: 0.5,
    });
    ackee_import::import(&request).unwrap();
    let settings = settings_of(&model_path);
    assert_eq!(
        &settings.lods[..2],
        &hand[..],
        "the hand-written levels come first, unchanged"
    );
    assert_eq!(settings.lods.len(), 4);
    assert!(
        settings.lods[2..]
            .iter()
            .all(|l| l.imported && l.screen_size < 0.2)
    );

    // A reimport replaces its own levels and still keeps the hand-written ones.
    let again = ackee_import::reimport(&model_path).unwrap();
    let settings = settings_of(&again.model_path);
    assert_eq!(&settings.lods[..2], &hand[..]);
    assert_eq!(settings.lods.len(), 4);

    // Fewer levels next time: the one no longer made is gone from the settings and the disk.
    let mut fewer = request.clone();
    fewer.settings.lods = Some(AutoLods {
        count: 1,
        ratio: 0.5,
    });
    ackee_import::import(&fewer).unwrap();
    let settings = settings_of(&model_path);
    assert_eq!(settings.lods.len(), 3);
    assert!(!into.join("boulder_LOD2.glb").exists());
    assert!(into.join("boulder_LOD1.glb").exists());
}

/// Phase 75f: a skinned model's levels keep its skeleton, and every vertex of a level is bound
/// as the source vertex at its place (or the nearest one) is.
#[test]
fn skinned_models_get_levels_that_keep_their_skins() {
    let dir = scratch("skinned");
    let mut model = ModelData::default();
    let mut mesh = boulder();
    // The upper half follows joint 1, the lower joint 0, blended across the middle.
    let bind = |p: &[f32; 3]| {
        let t = (p[1] * 2.0 + 0.5).clamp(0.0, 1.0);
        ([0u16, 1, 0, 0], [1.0 - t, t, 0.0, 0.0])
    };
    mesh.joints = mesh.positions.iter().map(|p| bind(p).0).collect();
    mesh.weights = mesh.positions.iter().map(|p| bind(p).1).collect();
    let source_mesh = mesh.clone();
    model.primitives.push(Primitive::new(
        mesh,
        None,
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    model.skeleton = Some(Skeleton {
        joints: vec![
            Joint {
                name: "Root".into(),
                parent: None,
                rest: JointPose::default(),
            },
            Joint {
                name: "Head".into(),
                parent: Some(0),
                rest: JointPose::default(),
            },
        ],
        inverse_bind: vec![Mat4::IDENTITY, Mat4::IDENTITY],
        root: Mat4::IDENTITY,
    });
    let source = dir.join("golem.glb");
    std::fs::write(&source, ackee_asset::export_glb(&model)).unwrap();
    let mut request = ImportRequest::new(&source, dir.join("assets"));
    request.settings.lods = Some(AutoLods::default());
    let imported = ackee_import::import(&request).unwrap();
    // The levels are written beside it for the character's levels file, not listed in the
    // model's settings (which only static models draw from).
    assert!(settings_of(&imported.model_path).lods.is_empty());
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.contains("character's levels file")),
        "{:?}",
        imported.warnings
    );
    let levels: Vec<_> = (1..=AutoLods::default().count)
        .map(|n| dir.join(format!("assets/golem_LOD{n}.glb")))
        .collect();
    let source_triangles = source_mesh.indices.len() / 3;
    let mut previous = source_triangles;
    for path in &levels {
        assert!(imported.written.contains(path), "{}", path.display());
        let level = ackee_asset::load_gltf(path).unwrap();
        assert_eq!(level.skeleton.as_ref().map(|s| s.joints.len()), Some(2));
        let mesh = &level.primitives[0].mesh;
        assert!(mesh.is_skinned());
        assert_eq!(mesh.joints.len(), mesh.positions.len());
        assert_eq!(mesh.weights.len(), mesh.positions.len());
        let triangles = mesh.indices.len() / 3;
        assert!(triangles < previous, "{triangles} of {previous}");
        previous = triangles;
        // Each vertex bound as the source is where it stands, give or take the blend's slope
        // across the distance to the nearest source vertex.
        for (p, w) in mesh.positions.iter().zip(&mesh.weights) {
            let expected = bind(p).1;
            assert!((w[0] + w[1] - 1.0).abs() < 1e-3, "{w:?}");
            assert!(
                (w[1] - expected[1]).abs() < 0.3,
                "{p:?}: {w:?} against {expected:?}"
            );
        }
    }
    // The same source makes the same levels.
    let mut again = ImportRequest::new(&source, dir.join("again"));
    again.settings.lods = Some(AutoLods::default());
    ackee_import::import(&again).unwrap();
    for n in 1..=AutoLods::default().count {
        let name = format!("golem_LOD{n}.glb");
        assert_eq!(
            std::fs::read(dir.join("assets").join(&name)).unwrap(),
            std::fs::read(dir.join("again").join(&name)).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn collider_modes() {
    let dir = scratch("colliders");
    let single = write_model(&dir, "ball.glb", vec![(boulder(), Mat4::IDENTITY)]);
    let lifted = Mat4::from_translation(Vec3::new(0.0, 3.0, 0.0));
    let pair = write_model(
        &dir,
        "pair.glb",
        vec![(boulder(), Mat4::IDENTITY), (MeshData::cube(1.0), lifted)],
    );
    let import = |source: &Path, mode: ColliderImport, into: &str| {
        let mut request = ImportRequest::new(source, dir.join(into));
        request.settings.collider = mode;
        let imported = ackee_import::import(&request).unwrap();
        let settings = settings_of(&imported.model_path);
        (imported, settings)
    };

    let (_, settings) = import(&single, ColliderImport::None, "none");
    assert!(settings.colliders.is_empty());
    let (_, settings) = import(&single, ColliderImport::Convention, "convention");
    assert!(
        settings.colliders.is_empty(),
        "no named collision, no collider"
    );

    let (imported, settings) = import(&pair, ColliderImport::Box, "box");
    let (min, max) = bounds(&imported.model);
    let ShapeDesc::Cuboid { half_extents } = settings.colliders[0].shape else {
        panic!("{:?}", settings.colliders);
    };
    assert!(Vec3::from(half_extents).abs_diff_eq((max - min) * 0.5, 1e-5));
    assert!(Vec3::from(settings.colliders[0].translation).abs_diff_eq((max + min) * 0.5, 1e-5));

    // One rigid primitive is its own hull: nothing more is written.
    let (imported, settings) = import(&single, ColliderImport::Convex, "convex-one");
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::ConvexHull {
            mesh: "ball.glb".into()
        }
    );
    assert_eq!(imported.written.len(), 2);

    // Two primitives are merged into a collision file, in the model's frame.
    let (imported, settings) = import(&pair, ColliderImport::Convex, "convex-two");
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::ConvexHull {
            mesh: "pair_collision.glb".into()
        }
    );
    let collision = dir.join("convex-two/pair_collision.glb");
    assert!(imported.written.contains(&collision));
    let hull = ackee_asset::load_gltf(&collision).unwrap();
    assert_eq!(hull.primitives.len(), 1);
    assert_eq!(triangles(&hull), triangles(&imported.model));
    let (hmin, hmax) = bounds(&hull);
    let (min, max) = bounds(&imported.model);
    assert!(hmin.abs_diff_eq(min, 1e-5) && hmax.abs_diff_eq(max, 1e-5));

    let (_, settings) = import(&pair, ColliderImport::Mesh, "mesh");
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::TriMesh {
            mesh: "pair_collision.glb".into()
        }
    );

    // Phase 75f: convex pieces, each a hull file of its own. The pair is a ball and a cube
    // above it, apart: at least two pieces, every one a hull file written beside the model.
    let (imported, settings) = import(&pair, ColliderImport::Decompose, "decompose");
    assert!(settings.colliders.len() >= 2, "{:?}", settings.colliders);
    for (index, collider) in settings.colliders.iter().enumerate() {
        let name = format!("pair_UCX{index}.glb");
        assert_eq!(collider.shape, ShapeDesc::ConvexHull { mesh: name.clone() });
        let file = dir.join("decompose").join(&name);
        assert!(imported.written.contains(&file), "{}", file.display());
        let hull = ackee_asset::load_gltf(&file).unwrap();
        let (hmin, hmax) = bounds(&hull);
        let (min, max) = bounds(&imported.model);
        let slack = Vec3::splat(0.1);
        assert!(hmin.cmpge(min - slack).all() && hmax.cmple(max + slack).all());
    }
    let (_, again) = import(&pair, ColliderImport::Decompose, "decompose-again");
    assert_eq!(
        again.colliders, settings.colliders,
        "the same pieces every time"
    );
    for index in 0..settings.colliders.len() {
        let name = format!("pair_UCX{index}.glb");
        assert_eq!(
            std::fs::read(dir.join("decompose").join(&name)).unwrap(),
            std::fs::read(dir.join("decompose-again").join(&name)).unwrap()
        );
    }
}

#[test]
fn levels_and_colliders_are_named_from_the_asset_root() {
    let dir = scratch("root");
    let project = dir.join("game");
    std::fs::create_dir_all(project.join("assets/props")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        "[project]\nname = \"game\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\n",
    )
    .unwrap();
    let source = write_model(
        &dir,
        "pair.glb",
        vec![
            (boulder(), Mat4::IDENTITY),
            (MeshData::cube(1.0), Mat4::IDENTITY),
        ],
    );
    let mut request = ImportRequest::new(&source, project.join("assets/props"));
    request.settings.lods = Some(AutoLods {
        count: 1,
        ratio: 0.5,
    });
    request.settings.collider = ColliderImport::Mesh;
    let imported = ackee_import::import(&request).unwrap();
    let settings = settings_of(&imported.model_path);
    assert_eq!(
        settings.lods[1].model.as_deref(),
        Some("props/pair_LOD1.glb")
    );
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::TriMesh {
            mesh: "props/pair_collision.glb".into()
        }
    );
}

/// A `.glb` with its JSON changed by `edit`, the binary chunk kept.
fn edit_glb(glb: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    edit(&mut json);
    let mut text = serde_json::to_vec(&json).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let bin = &glb[20 + json_len..];
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(bin);
    out
}

#[test]
fn gltf_sources_follow_the_conventions_too() {
    let dir = scratch("gltf-conventions");
    let mut model = ModelData::default();
    let mut ball = Primitive::new(boulder(), None, Mat4::IDENTITY.to_cols_array_2d());
    ball.name = Some("Ball".into());
    let mut hull = Primitive::new(MeshData::cube(2.5), None, Mat4::IDENTITY.to_cols_array_2d());
    hull.name = Some("UCX_Ball".into());
    model.primitives = vec![ball, hull];
    let glb = edit_glb(&ackee_asset::export_glb(&model), |json| {
        let nodes = json["nodes"].as_array_mut().unwrap();
        nodes.push(serde_json::json!({ "name": "SOCKET_Handle", "translation": [0.0, 1.5, 0.0] }));
        let socket = nodes.len() - 1;
        json["scenes"][0]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(socket.into());
    });
    let source = dir.join("ball.glb");
    std::fs::write(&source, glb).unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("assets"))).unwrap();
    assert!(
        !imported.copied,
        "a model with collision taken out is not the file any more"
    );
    assert_eq!(imported.model.primitives.len(), 1);
    let settings = settings_of(&imported.model_path);
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::ConvexHull {
            mesh: "ball_UCX0.glb".into()
        }
    );
    assert_eq!(settings.sockets.len(), 1);
    assert_eq!(settings.sockets[0].name, "Handle");
    assert_eq!(settings.sockets[0].translation, [0.0, 1.5, 0.0]);
}
