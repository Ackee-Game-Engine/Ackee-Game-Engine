//! `ackee terrain` (Phase 51h): generating, building, importing (TIFF among the rest),
//! exporting, scattering clear of a scene's colliders, tracing rivers and previewing, from the
//! command line.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ackee_engine::terrain::{StackBlend, StackLayer, StackSource, TerrainAsset, TerrainManifest};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cli-terrain")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    dir
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("the ackee binary runs")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn succeeds(args: &[&str], cwd: &Path) -> String {
    let output = ackee(args, cwd);
    let said = text(&output);
    assert!(output.status.success(), "ackee {}: {said}", args.join(" "));
    said
}

const GRAPH: &str = r#"(
    seed: 2,
    world_size: 512.0,
    height_range: 100.0,
    tiles: (2, 1),
    nodes: [
        (name: "valley", op: Ramp(from: (0.0, 0.0), to: (0.0, 0.5))),
        (name: "hills", op: Fbm(frequency: 5.0, octaves: 4)),
        (name: "small", op: Scale(input: "hills", scale: 0.2)),
        (name: "land", op: Add(a: "valley", b: "small")),
        (name: "worn", op: ThermalErosion(input: "land", iterations: 4, angle: 35.0)),
        (name: "flow", op: FlowAccumulation(input: "worn")),
        (name: "rivers", op: RiverCarve(input: "worn", threshold: 0.8, depth: 0.01)),
        (name: "steep", op: Slope(input: "rivers", min: 30.0, max: 90.0)),
    ],
    outputs: (height: "rivers", splat: [(layer: 1, mask: "steep")], flow: Some("flow")),
)"#;

#[test]
fn a_terrain_is_generated_built_and_traded_from_the_command_line() {
    let dir = scratch("trade");
    std::fs::write(dir.join("terrain/land.terraingen.ron"), GRAPH).unwrap();
    let said = succeeds(
        &[
            "terrain",
            "generate",
            "terrain/land.terraingen.ron",
            "--out",
            "terrain/land.terrain.ron",
            "--seed",
            "9",
        ],
        &dir,
    );
    assert!(said.contains("generated 2 × 1 tiles (seed 9)"), "{said}");
    let generated = TerrainAsset::load(&dir.join("terrain/land.terrain.ron")).unwrap();
    generated.check_seams().unwrap();
    assert!(generated.manifest.hashes.iter().all(|&h| h != 0));

    // Out as PNG, RAW, EXR and TIFF, and the splat weights.
    for out in ["out.png", "out.r16", "out.exr", "out.tif"] {
        succeeds(
            &[
                "terrain",
                "export",
                "terrain/land.terrain.ron",
                "--height",
                out,
            ],
            &dir,
        );
        assert!(dir.join(out).exists(), "{out}");
    }
    succeeds(
        &[
            "terrain",
            "export",
            "terrain/land.terrain.ron",
            "--splat",
            "splat.png",
        ],
        &dir,
    );
    assert!(dir.join("splat.png").exists() && dir.join("splat_1.png").exists());

    // Back in from the TIFF (32-bit float greyscale, as Gaea and World Machine write): the same
    // heights within a step, and into a region of the grid.
    let mut flat = generated.clone();
    for (x, z) in flat.manifest.tile_coords().collect::<Vec<_>>() {
        flat.tile_mut(x, z).heights_mut().fill(0);
    }
    flat.update_hashes();
    flat.save(&dir.join("terrain/flat.terrain.ron")).unwrap();
    let said = succeeds(
        &["terrain", "import", "terrain/flat.terrain.ron", "out.tif"],
        &dir,
    );
    assert!(said.contains("513 × 257"), "{said}");
    let imported = TerrainAsset::load(&dir.join("terrain/flat.terrain.ron")).unwrap();
    for (x, z) in imported.manifest.tile_coords() {
        let worst = imported
            .tile(x, z)
            .heights()
            .iter()
            .zip(generated.tile(x, z).heights())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "tile ({x}, {z}) is {worst} steps off");
    }
    let said = succeeds(
        &[
            "terrain",
            "import",
            "terrain/flat.terrain.ron",
            "out.png",
            "--region",
            "300,10,100,100",
        ],
        &dir,
    );
    assert!(said.contains("1 tiles changed"), "{said}");

    // A stacked terrain is rebuilt from its stack, its hashes recorded.
    let mut manifest = TerrainManifest::load(&dir.join("terrain/land.terrain.ron")).unwrap();
    manifest.stack = vec![StackLayer {
        name: "Land".into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source: StackSource::Generator {
            graph: "land.terraingen.ron".into(),
        },
    }];
    std::fs::write(dir.join("terrain/land.terrain.ron"), manifest.to_ron()).unwrap();
    let said = succeeds(&["terrain", "build", "terrain/land.terrain.ron"], &dir);
    assert!(said.contains("built 2 tiles"), "{said}");
}

#[test]
fn scatter_rivers_and_previews_from_the_command_line() {
    let dir = scratch("scatter");
    std::fs::write(dir.join("terrain/land.terraingen.ron"), GRAPH).unwrap();
    succeeds(
        &[
            "terrain",
            "generate",
            "terrain/land.terraingen.ron",
            "--out",
            "terrain/land.terrain.ron",
        ],
        &dir,
    );
    std::fs::write(
        dir.join("terrain/forest.scatter.ron"),
        r#"(seed: 3, cell: 32.0, layers: [
            (name: "pines", place: Tree(0), radius: 6.0),
            (name: "rocks", place: Prefab("prefabs/rock.prefab.ron"), radius: 4.0, density: 0.5),
        ])"#,
    )
    .unwrap();
    // A scene with the terrain and a hut on it, which the forest keeps clear of.
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Land"), terrain: Some((asset: "terrain/land.terrain.ron", world_size: 512.0, height_scale: 100.0))),
    (name: Some("Hut"), transform: (translation: (-100.0, 0.0, 0.0)), collider: Some((shape: Ball(radius: 20.0)))),
])"#,
    )
    .unwrap();
    let said = succeeds(
        &[
            "terrain",
            "scatter",
            "terrain/land.terrain.ron",
            "terrain/forest.scatter.ron",
            "--world-size",
            "512",
            "--height",
            "100",
            "--props",
            "props.json",
            "--obstacles",
            "level.ron",
        ],
        &dir,
    );
    assert!(said.contains("trees"), "{said}");
    let asset = TerrainAsset::load(&dir.join("terrain/land.terrain.ron")).unwrap();
    let trees: Vec<(f32, f32)> = asset
        .manifest
        .tile_coords()
        .flat_map(|(x, z)| {
            asset
                .tile(x, z)
                .trees()
                .iter()
                .map(move |t| ((x * 256) as f32 + t.column, (z * 256) as f32 + t.row))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(trees.len() > 50, "{}", trees.len());
    // The hut is at (156, 128) in the terrain's metres (its centre at the origin, 512 × 256).
    for (x, z) in &trees {
        let d = ((x - 156.0).powi(2) + (z - 128.0).powi(2)).sqrt();
        assert!(d >= 20.0 + 3.0 - 1e-3, "a tree {d} m from the hut");
    }
    let props = std::fs::read_to_string(dir.join("props.json")).unwrap();
    assert!(props.contains("rock.prefab.ron"), "{props}");

    // The obstacles written into the scatter file, for the stack's rebuilds.
    succeeds(
        &[
            "terrain",
            "obstacles",
            "level.ron",
            "terrain/forest.scatter.ron",
            "--terrain",
            "terrain/land.terrain.ron",
        ],
        &dir,
    );
    let scatter = std::fs::read_to_string(dir.join("terrain/forest.scatter.ron")).unwrap();
    assert!(
        scatter.contains("obstacles") && scatter.contains("156"),
        "{scatter}"
    );

    // Rivers as splines and as water bodies.
    let said = succeeds(
        &[
            "terrain",
            "rivers",
            "terrain/land.terraingen.ron",
            "--out",
            "rivers",
            "--threshold",
            "0.7",
            "--min-length",
            "40",
            "--water",
        ],
        &dir,
    );
    assert!(said.contains("traced"), "{said}");
    let spline = std::fs::read_to_string(dir.join("rivers/river_0.spline.ron")).unwrap();
    assert!(spline.contains("Carve"), "{spline}");
    assert!(dir.join("rivers/river_0.water.ron").exists());

    // A preview of a node, on the CPU and (with a GPU) on the GPU held to it.
    let said = succeeds(
        &[
            "terrain",
            "preview",
            "terrain/land.terraingen.ron",
            "--out",
            "preview.png",
            "--node",
            "steep",
            "--cpu",
        ],
        &dir,
    );
    assert!(said.contains("on the CPU"), "{said}");
    assert!(dir.join("preview.png").exists());
    let gpu = ackee(
        &[
            "terrain",
            "preview",
            "terrain/land.terraingen.ron",
            "--out",
            "preview_gpu.png",
            "--region",
            "0,0,300,200",
            "--gpu",
        ],
        &dir,
    );
    if std::env::var_os("ACKEE_REQUIRE_GPU").is_some() {
        let said = text(&gpu);
        assert!(
            gpu.status.success() && said.contains("on the GPU"),
            "{said}"
        );
    }
}

#[test]
fn mistakes_are_reported_with_the_usage() {
    let dir = scratch("mistakes");
    let output = ackee(&["terrain", "frobnicate"], &dir);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("unknown terrain action"),
        "{}",
        text(&output)
    );
    let output = ackee(&["terrain", "generate", "missing.terraingen.ron"], &dir);
    assert!(text(&output).contains("needs --out"), "{}", text(&output));
    let output = ackee(
        &["terrain", "rivers", "missing.terraingen.ron", "--out", "x"],
        &dir,
    );
    assert!(text(&output).contains("cannot read"), "{}", text(&output));
}
