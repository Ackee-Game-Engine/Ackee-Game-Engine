//! OBJ through tobj, with and without its MTL.

use std::path::PathBuf;

use ackee_asset::{AlphaMode, ImageData};
use ackee_import::{ImportRequest, ModelSettings, ShapeDesc};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-obj-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A unit cube, no normals, a UV per corner.
fn cube_obj(name: &str, offset: [f32; 3], material: Option<&str>) -> String {
    let mut text = format!("o {name}\n");
    for z in [0.0, 1.0] {
        for y in [0.0, 1.0] {
            for x in [0.0, 1.0] {
                text += &format!("v {} {} {}\n", x + offset[0], y + offset[1], z + offset[2]);
            }
        }
    }
    text += "vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n";
    if let Some(material) = material {
        text += &format!("usemtl {material}\n");
    }
    // Corners are 1-based: index = 1 + x + 2y + 4z.
    for face in [
        [1, 3, 4, 2], // -Z
        [5, 6, 8, 7], // +Z
        [1, 2, 6, 5], // -Y
        [3, 7, 8, 4], // +Y
        [1, 5, 7, 3], // -X
        [2, 4, 8, 6], // +X
    ] {
        text += &format!(
            "f {}/1 {}/2 {}/3 {}/4\n",
            face[0], face[1], face[2], face[3]
        );
    }
    text
}

fn settings_of(model: &std::path::Path) -> ModelSettings {
    let path = ModelSettings::path_for(model);
    ModelSettings::parse(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

#[test]
fn an_obj_without_an_mtl_gets_normals_and_flipped_uvs() {
    let dir = scratch("plain");
    let source = dir.join("block.obj");
    std::fs::write(&source, cube_obj("Block", [0.0; 3], None)).unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap();
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    let model = &imported.model;
    assert_eq!(model.primitives.len(), 1);
    assert_eq!(model.primitives[0].name.as_deref(), Some("Block"));
    assert_eq!(model.primitives[0].material, None);
    let mesh = &model.primitives[0].mesh;
    assert_eq!(mesh.indices.len(), 36);
    // Generated normals keep the cube's edges: each is one of the six face directions, and
    // points out of the cube.
    assert_eq!(mesh.normals.len(), mesh.positions.len());
    for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
        assert_eq!(n.iter().filter(|c| c.abs() > 0.999).count(), 1, "{n:?}");
        let outward = (0..3).any(|k| n[k] > 0.5 && p[k] == 1.0 || n[k] < -0.5 && p[k] == 0.0);
        assert!(outward, "{p:?} {n:?}");
    }
    // Faces wind counter-clockwise seen from outside.
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| glam::Vec3::from(mesh.positions[i as usize]));
        let n = glam::Vec3::from(mesh.normals[t[0] as usize]);
        assert!((b - a).cross(c - a).dot(n) > 0.0);
    }
    // `vt 0 0` is the bottom left in OBJ and the top left in glTF.
    assert!(mesh.uvs.contains(&[0.0, 1.0]));
    assert_eq!(mesh.tangents.len(), mesh.positions.len());
    ackee_asset::load_gltf(&imported.model_path).unwrap();
}

#[test]
fn an_obj_with_an_mtl_and_its_pbr_extension() {
    let dir = scratch("mtl");
    let texture = |name: &str, value: u8| {
        ImageData {
            width: 2,
            height: 2,
            rgba8: [value, value, value, 255].repeat(4),
        }
        .save_png(dir.join(name))
        .unwrap();
    };
    texture("albedo.png", 200);
    texture("normal.png", 128);
    texture("rough.png", 64);
    texture("metal.png", 255);
    std::fs::write(
        dir.join("props.mtl"),
        "newmtl Painted\n\
         Kd 0.8 0.2 0.1\n\
         Ns 250\n\
         d 1\n\
         newmtl Brushed\n\
         Kd 1 1 1\n\
         map_Kd albedo.png\n\
         norm -bm 0.5 normal.png\n\
         Pr 0.3\n\
         Pm 1.0\n\
         map_Pr rough.png\n\
         map_Pm metal.png\n\
         newmtl Glass\n\
         Kd 0.9 0.9 1\n\
         Pr 0.05\n\
         d 0.25\n",
    )
    .unwrap();
    let mut obj = String::from("mtllib props.mtl\n");
    obj += &cube_obj("Painted", [0.0; 3], Some("Painted"));
    // OBJ indices are file-wide: shift the second and third cubes'.
    let shift = |text: String, by: usize| -> String {
        text.lines()
            .map(|line| {
                if let Some(rest) = line.strip_prefix("f ") {
                    let corners: Vec<String> = rest
                        .split_whitespace()
                        .map(|c| {
                            let (v, t) = c.split_once('/').unwrap();
                            format!(
                                "{}/{}",
                                v.parse::<usize>().unwrap() + by,
                                t.parse::<usize>().unwrap() + by / 2
                            )
                        })
                        .collect();
                    format!("f {}\n", corners.join(" "))
                } else {
                    format!("{line}\n")
                }
            })
            .collect()
    };
    obj += &shift(cube_obj("Brushed", [2.0, 0.0, 0.0], Some("Brushed")), 8);
    obj += &shift(cube_obj("Glass", [4.0, 0.0, 0.0], Some("Glass")), 16);
    let source = dir.join("props.obj");
    std::fs::write(&source, obj).unwrap();

    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap();
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    let model = &imported.model;
    assert_eq!(model.primitives.len(), 3);
    let material = |name: &str| {
        let primitive = model
            .primitives
            .iter()
            .find(|p| p.name.as_deref() == Some(name))
            .unwrap();
        &model.materials[primitive.material.unwrap()]
    };

    let painted = material("Painted");
    assert_eq!(painted.base_color_factor, [0.8, 0.2, 0.1, 1.0]);
    assert_eq!(painted.metallic_factor, 0.0);
    assert!((painted.roughness_factor - 0.5).abs() < 1e-5, "from Ns");
    assert!(painted.base_color_texture.is_none());

    let brushed = material("Brushed");
    assert!(brushed.base_color_texture.is_some());
    assert!(brushed.normal_texture.is_some(), "`norm`, options and all");
    assert_eq!(
        (brushed.metallic_factor, brushed.roughness_factor),
        (1.0, 1.0)
    );
    let packed = brushed.metallic_roughness_texture.unwrap();
    let packed = model.images[packed.image].image();
    assert_eq!(
        packed.pixel(0, 0),
        [255, 64, 255, 255],
        "roughness in G, metallic in B"
    );

    let glass = material("Glass");
    assert_eq!(glass.alpha_mode, AlphaMode::Blend);
    assert_eq!(glass.base_color_factor[3], 0.25);
    assert!((glass.roughness_factor - 0.05).abs() < 1e-6);

    // The maps travel inside the .glb.
    let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
    assert_eq!(loaded.images.len(), 3);
    assert_eq!(loaded.materials.len(), 3);
}

#[test]
fn a_missing_mtl_or_texture_is_a_warning() {
    let dir = scratch("missing");
    std::fs::write(dir.join("here.mtl"), "newmtl Stone\nmap_Kd gone.png\n").unwrap();
    let source = dir.join("rock.obj");
    std::fs::write(
        &source,
        format!(
            "mtllib here.mtl\n{}",
            cube_obj("Rock", [0.0; 3], Some("Stone"))
        ),
    )
    .unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("a"))).unwrap();
    assert!(
        imported.warnings.iter().any(|w| w.contains("gone.png")),
        "{:?}",
        imported.warnings
    );

    let source = dir.join("orphan.obj");
    std::fs::write(
        &source,
        format!(
            "mtllib elsewhere.mtl\n{}",
            cube_obj("Rock", [0.0; 3], Some("Stone"))
        ),
    )
    .unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("b"))).unwrap();
    assert!(
        imported.warnings.iter().any(|w| w.contains("MTL")),
        "{:?}",
        imported.warnings
    );
    assert_eq!(imported.model.primitives.len(), 1);
}

#[test]
fn conventions_apply_to_obj_objects() {
    let dir = scratch("conventions");
    let mut obj = cube_obj("Crate", [0.0; 3], None);
    obj += &cube_obj("UBX_Crate", [0.0; 3], None)
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("f ") {
                let corners: Vec<String> = rest
                    .split_whitespace()
                    .map(|c| {
                        let (v, t) = c.split_once('/').unwrap();
                        format!("{}/{t}", v.parse::<usize>().unwrap() + 8)
                    })
                    .collect();
                format!("f {}\n", corners.join(" "))
            } else {
                format!("{line}\n")
            }
        })
        .collect::<String>();
    let source = dir.join("crate.obj");
    std::fs::write(&source, obj).unwrap();
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap();
    assert_eq!(imported.model.primitives.len(), 1);
    let settings = settings_of(&imported.model_path);
    assert_eq!(settings.colliders.len(), 1);
    assert_eq!(
        settings.colliders[0].shape,
        ShapeDesc::Cuboid {
            half_extents: [0.5, 0.5, 0.5]
        }
    );
    assert_eq!(settings.colliders[0].translation, [0.5, 0.5, 0.5]);
}

#[test]
fn obj_imports_are_byte_identical() {
    let dir = scratch("repeat");
    let source = dir.join("block.obj");
    std::fs::write(&source, cube_obj("Block", [0.0; 3], None)).unwrap();
    let a = ackee_import::import(&ImportRequest::new(&source, dir.join("a"))).unwrap();
    let b = ackee_import::import(&ImportRequest::new(&source, dir.join("b"))).unwrap();
    assert_eq!(
        std::fs::read(&a.model_path).unwrap(),
        std::fs::read(&b.model_path).unwrap()
    );
}
