//! Phase 57h: an import bakes maps from a high-poly mesh onto the model's UVs when its
//! settings ask -- the normal and occlusion maps and a material wearing them, or whichever
//! maps are asked for -- from a cage mesh where one is given, records where the high-poly and
//! the cage are, and refuses a cage that is not the model's shape before writing anything.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ackee_import::{ImportRequest, ImportSettings};
use ackee_scene::format::{MaterialDesc, MeshMapImport, ModelSettings};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-baked-maps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A cube `half` across each way, each face its own square of a 3 × 2 UV layout.
fn cube_obj(half: f32) -> String {
    let mut obj = String::new();
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    for (f, (n, u, v)) in faces.iter().enumerate() {
        let (cu, cv) = ((f % 3) as f32 / 3.0, (f / 3) as f32 / 2.0);
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let p: Vec<f32> = (0..3)
                .map(|k| (n[k] + u[k] * a + v[k] * b) * half)
                .collect();
            writeln!(obj, "v {} {} {}", p[0], p[1], p[2]).unwrap();
            // A margin inside each square, so no texel is shared between faces.
            writeln!(
                obj,
                "vt {} {}",
                cu + (0.02 + 0.96 * (a + 1.0) / 2.0) / 3.0,
                cv + (0.02 + 0.96 * (1.0 - (b + 1.0) / 2.0)) / 2.0
            )
            .unwrap();
            writeln!(obj, "vn {} {} {}", n[0], n[1], n[2]).unwrap();
        }
        let i = f * 4 + 1;
        writeln!(
            obj,
            "f {i}/{i}/{i} {}/{}/{} {}/{}/{}",
            i + 1,
            i + 1,
            i + 1,
            i + 2,
            i + 2,
            i + 2
        )
        .unwrap();
        writeln!(
            obj,
            "f {i}/{i}/{i} {}/{}/{} {}/{}/{}",
            i + 2,
            i + 2,
            i + 2,
            i + 3,
            i + 3,
            i + 3
        )
        .unwrap();
    }
    obj
}

/// A sphere of `radius`, smooth normals.
fn sphere_obj(radius: f32) -> String {
    let (segments, rings) = (64, 32);
    let mut obj = String::new();
    for r in 0..=rings {
        let theta = r as f32 / rings as f32 * std::f32::consts::PI;
        for s in 0..=segments {
            let phi = s as f32 / segments as f32 * std::f32::consts::TAU;
            let n = [
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            ];
            writeln!(
                obj,
                "v {} {} {}",
                n[0] * radius,
                n[1] * radius,
                n[2] * radius
            )
            .unwrap();
            writeln!(obj, "vn {} {} {}", n[0], n[1], n[2]).unwrap();
        }
    }
    let row = segments + 1;
    for r in 0..rings {
        for s in 0..segments {
            let a = r * row + s + 1;
            let (b, c, d) = (a + 1, a + row, a + row + 1);
            writeln!(obj, "f {a}//{a} {b}//{b} {c}//{c}").unwrap();
            writeln!(obj, "f {b}//{b} {d}//{d} {c}//{c}").unwrap();
        }
    }
    obj
}

fn import_with(dir: &Path, maps: MeshMapImport) -> Result<ackee_import::Imported, String> {
    let request = ImportRequest {
        settings: ImportSettings {
            mesh_maps: Some(maps),
            ..ImportSettings::default()
        },
        asset_root: Some(dir.to_path_buf()),
        overwrite: true,
        ..ImportRequest::new(dir.join("sources/box.obj"), dir.join("models"))
    };
    ackee_import::import(&request).map_err(|e| e.to_string())
}

#[test]
fn an_import_bakes_maps_from_a_high_poly_mesh() {
    let dir = scratch("import");
    // A project, so the settings name the high-poly model relative to the model.
    std::fs::write(dir.join("ackee.toml"), "").unwrap();
    std::fs::create_dir_all(dir.join("sources")).unwrap();
    std::fs::write(dir.join("sources/box.obj"), cube_obj(0.5)).unwrap();
    std::fs::write(dir.join("sources/round.obj"), sphere_obj(0.6)).unwrap();
    let imported = import_with(
        &dir,
        MeshMapImport {
            high_poly: dir.join("sources/round.obj").to_string_lossy().into_owned(),
            size: 96,
            ray_distance: 0.4,
            ao_rays: 8,
            thickness: true,
            curvature: true,
            position: true,
            ..MeshMapImport::default()
        },
    )
    .unwrap();
    let models = dir.join("models");
    for file in [
        "box_normal.png",
        "box_ao.png",
        "box_thickness.png",
        "box_curvature.png",
        "box_position.png",
        "box_baked.material.ron",
    ] {
        assert!(
            imported.written.contains(&models.join(file)),
            "{file} written: {:?}",
            imported.written
        );
    }
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.contains("baked 96² maps")),
        "{:?}",
        imported.warnings
    );
    // The normal map is not flat: the sphere bulges out of each face's middle and its sides
    // lean away towards the face's edges.
    let normal = ackee_asset::load_image(models.join("box_normal.png")).unwrap();
    let mut leaning = 0;
    for texel in normal.rgba8.as_chunks::<4>().0 {
        if texel[0].abs_diff(128) > 20 || texel[1].abs_diff(128) > 20 {
            leaning += 1;
        }
    }
    assert!(leaning > 1000, "{leaning} texels lean");
    // The material wears the normal and occlusion maps, named from the asset root.
    let text = std::fs::read_to_string(models.join("box_baked.material.ron")).unwrap();
    let material = MaterialDesc::parse(&text, &models.join("box_baked.material.ron")).unwrap();
    assert_eq!(
        material.normal_map.as_deref(),
        Some("models/box_normal.png")
    );
    assert_eq!(material.occlusion_map.as_deref(), Some("models/box_ao.png"));
    // The settings record the high-poly model relative to the model, as the source is.
    let settings = std::fs::read_to_string(&imported.settings_path).unwrap();
    let settings = ModelSettings::parse(&settings, &imported.settings_path).unwrap();
    let recorded = settings.import.unwrap().mesh_maps.unwrap();
    assert_eq!(recorded.high_poly, "../sources/round.obj");
    // A reimport bakes the same maps again over its own.
    let again = ackee_import::reimport(&imported.model_path).unwrap();
    assert!(again.written.contains(&models.join("box_normal.png")));
    let normal_again = ackee_asset::load_image(models.join("box_normal.png")).unwrap();
    assert!(
        normal.rgba8 == normal_again.rgba8,
        "the CPU's bake is the same twice"
    );
}

#[test]
fn a_cage_mesh_starts_the_rays_and_a_wrong_cage_is_refused() {
    let dir = scratch("cage");
    std::fs::create_dir_all(dir.join("sources")).unwrap();
    std::fs::write(dir.join("sources/box.obj"), cube_obj(0.5)).unwrap();
    std::fs::write(dir.join("sources/round.obj"), sphere_obj(0.6)).unwrap();
    // The cage: the box pushed out, the same vertices and triangles.
    std::fs::write(dir.join("sources/cage.obj"), cube_obj(0.9)).unwrap();
    let maps = |cage: &str| MeshMapImport {
        high_poly: "../sources/round.obj".into(),
        cage: Some(cage.into()),
        size: 64,
        ray_distance: 0.0001,
        ao_rays: 4,
        ..MeshMapImport::default()
    };
    let imported = import_with(&dir, maps("../sources/cage.obj")).unwrap();
    // With rays a tenth of a millimetre out along the normals nothing would be met; from the
    // cage, the sphere is.
    let normal = ackee_asset::load_image(dir.join("models/box_normal.png")).unwrap();
    let met = normal
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|t| t[0].abs_diff(128) > 4 || t[1].abs_diff(128) > 4)
        .count();
    assert!(met > 500, "{met} texels met the sphere from the cage");
    assert!(dir.join("models/box_ao.png").is_file());
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.contains("met the high-poly"))
    );
    // A cage of another shape is refused, and nothing new is written.
    std::fs::write(dir.join("sources/wrong.obj"), sphere_obj(1.0)).unwrap();
    let before = std::fs::read(dir.join("models/box.glb")).unwrap();
    let error = import_with(&dir, maps("../sources/wrong.obj")).unwrap_err();
    assert!(error.contains("same vertices and triangles"), "{error}");
    assert_eq!(std::fs::read(dir.join("models/box.glb")).unwrap(), before);
}
