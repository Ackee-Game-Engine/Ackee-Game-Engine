//! Makes the highlands sample's generated assets (Phase 51j): the pine and fern models, the
//! road along the valley floor (surveyed from the generator graph), and the terrain manifest
//! with its layer stack and the hashes of the tiles it builds.
//!
//! ```text
//! cargo run --release -p ackee_terragen --example make_highlands_assets
//! ```
//!
//! Every model here is made from code, so it is CC0 like the rest of the sample. The tiles it
//! builds are not committed; the manifest's hashes are, and the cook checks the tiles it builds
//! against them.

use std::path::{Path, PathBuf};

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_core::math::Mat4;
use ackee_terragen::build::{Hashes, build_tiles};
use ackee_terragen::graph::{Graph, Images};
use ackee_terragen::spline::{Spline, SplineMesh, SplineMode};
use ackee_terrain::stack::{StackBlend, StackLayer, StackSource};
use ackee_terrain::{TerrainAsset, TerrainLayer, TerrainManifest};

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/highlands_assets")
}

/// A ring of `segments` vertices at height `y` and radius `r`.
fn ring(mesh: &mut MeshData, segments: u32, r: f32, y: f32, slope: f32) {
    for i in 0..segments {
        let a = i as f32 / segments as f32 * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        mesh.positions.push([c * r, y, s * r]);
        let n = ackee_core::math::Vec3::new(c, slope, s).normalize();
        mesh.normals.push(n.to_array());
        mesh.uvs.push([i as f32 / segments as f32, y]);
    }
}

/// A closed cone or frustum from `(r0, y0)` to `(r1, y1)`, sides only, wound outwards.
fn frustum(segments: u32, r0: f32, y0: f32, r1: f32, y1: f32) -> MeshData {
    let mut mesh = MeshData::default();
    let slope = (r0 - r1) / (y1 - y0);
    ring(&mut mesh, segments, r0, y0, slope);
    ring(&mut mesh, segments, r1.max(0.001), y1, slope);
    for i in 0..segments {
        let j = (i + 1) % segments;
        let (a, b, c, d) = (i, j, segments + i, segments + j);
        mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
    }
    mesh
}

fn model(parts: Vec<(MeshData, [f32; 3])>) -> ModelData {
    let mut model = ModelData::default();
    for (index, (mesh, colour)) in parts.into_iter().enumerate() {
        model.materials.push(MaterialData {
            base_color_factor: [colour[0], colour[1], colour[2], 1.0],
            roughness_factor: 0.85,
            ..Default::default()
        });
        model.primitives.push(Primitive::new(
            mesh,
            Some(index),
            Mat4::IDENTITY.to_cols_array_2d(),
        ));
    }
    model
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    println!("wrote {}", path.display());
}

/// A pine: a trunk and three tiers of needles; `segments` sets how round it is.
fn pine(segments: u32) -> ModelData {
    let bark = [0.23, 0.15, 0.09];
    let needles = [0.07, 0.17, 0.08];
    let mut parts = vec![(frustum(segments.min(6), 0.28, 0.0, 0.18, 3.0), bark)];
    for (r, y0, y1) in [(2.6, 2.0, 6.5), (2.0, 4.8, 9.0), (1.3, 7.4, 11.5)] {
        parts.push((frustum(segments, r, y0, 0.0, y1), needles));
    }
    model(parts)
}

/// A fern: a low spray of fronds as one cone.
fn fern() -> ModelData {
    model(vec![(frustum(7, 0.7, 0.0, 0.05, 0.6), [0.13, 0.32, 0.1])])
}

fn main() {
    let dir = assets();
    write(
        &dir.join("models/pine.glb"),
        &ackee_asset::export_glb(&pine(9)),
    );
    write(
        &dir.join("models/pine_far.glb"),
        &ackee_asset::export_glb(&pine(4)),
    );
    write(
        &dir.join("models/fern.glb"),
        &ackee_asset::export_glb(&fern()),
    );
    // Heather: purple-brown speckle from the noise, tiling.
    let mut heather = image::RgbImage::new(128, 128);
    for (x, y, pixel) in heather.enumerate_pixels_mut() {
        let n = ackee_terragen::noise::fractal(
            ackee_terragen::noise::Fractal::Fbm,
            x as f32 / 16.0,
            y as f32 / 16.0,
            7,
            4,
            2.0,
            0.5,
        );
        let speck = ackee_terragen::noise::uniform(x as i32, y as i32, 3);
        let t = (n * 0.5 + 0.5).clamp(0.0, 1.0);
        let bloom = if speck > 0.82 { 1.0 } else { 0.0 };
        let r = 70.0 + 40.0 * t + 50.0 * bloom;
        let g = 52.0 + 20.0 * t;
        let b = 58.0 + 30.0 * t + 60.0 * bloom;
        *pixel = image::Rgb([r as u8, g as u8, b as u8]);
    }
    let heather_path = dir.join("textures/heather.png");
    heather.save(&heather_path).unwrap();
    println!("wrote {}", heather_path.display());

    // Survey the valley floor down the middle from the generator alone, for the road.
    let graph_path = dir.join("terrain/highlands.terraingen.ron");
    let graph = Graph::parse(&std::fs::read_to_string(&graph_path).unwrap()).unwrap();
    let generated =
        ackee_terragen::generate(&graph, &Images::new(), vec![TerrainLayer::new("ground")])
            .unwrap();
    let survey = ackee_terragen::heightmap::Heightmap::from_terrain(&generated.asset);
    let spacing = graph.spacing();
    let metres = |x: f32, z: f32| survey.sample(x / spacing, z / spacing) * graph.height_range;
    // The floor's lowest line, every 320 m, smoothed: the road follows it a little above.
    let mut points = Vec::new();
    for k in 0..=24 {
        let z = 256.0 + k as f32 * 320.0;
        let (mut best_x, mut best_h) = (4096.0, f32::MAX);
        for step in -12..=12 {
            let x = 4096.0 + step as f32 * 16.0;
            let h = metres(x, z);
            if h < best_h {
                (best_x, best_h) = (x, h);
            }
        }
        points.push([best_x, best_h + 1.5, z]);
    }
    let smoothed: Vec<[f32; 3]> = (0..points.len())
        .map(|i| {
            let a = points[i.saturating_sub(1)];
            let b = points[i];
            let c = points[(i + 1).min(points.len() - 1)];
            [
                (a[0] + 2.0 * b[0] + c[0]) / 4.0,
                (a[1] + 2.0 * b[1] + c[1]) / 4.0,
                b[2],
            ]
        })
        .collect();
    let road = Spline {
        points: smoothed
            .iter()
            .map(|p| [p[0].round(), (p[1] * 10.0).round() / 10.0, p[2]])
            .collect(),
        width: 6.0,
        falloff: 10.0,
        mode: SplineMode::Flatten,
        paint: Some((1, 1.5)),
        mesh: Some(SplineMesh {
            lift: 0.05,
            repeat: 8.0,
            color: [0.2, 0.19, 0.17],
        }),
        step: 4.0,
    };
    let road_text = format!(
        "// The road down the valley floor, surveyed from the generator graph by\n\
         // `cargo run --release -p ackee_terragen --example make_highlands_assets`. It levels the\n\
         // ground across six metres, fades out over ten, and lays gravel a metre and a half wider.\n{}\n",
        road.to_ron()
    );
    write(&dir.join("terrain/road.spline.ron"), road_text.as_bytes());

    // The manifest: its layers, foliage, biomes and stack. Hashes come from building it.
    let manifest_path = dir.join("terrain/highlands.terrain.ron");
    let layer = |name: &str, texture: &str, size: f32| {
        let mut layer = TerrainLayer::new(name);
        layer.size = size;
        layer.albedo_texture = Some(format!("textures/{texture}.png"));
        layer
    };
    let mut asset = TerrainAsset::new(
        graph.tiles,
        vec![
            layer("grass", "grass", 4.0),
            layer("gravel", "dirt", 3.0),
            layer("rock", "rock", 6.0),
            layer("heather", "heather", 4.0),
        ],
    );
    let mut manifest: TerrainManifest = asset.manifest.clone();
    manifest.trees = vec![
        "foliage/pine.foliage.ron".into(),
        "foliage/fern.foliage.ron".into(),
    ];
    manifest.biomes = vec!["forest".into(), "moor".into(), "tops".into()];
    manifest.grass = vec![ackee_terrain::GrassLayer {
        foliage: "foliage/grass.foliage.ron".into(),
        layer: Some("grass".into()),
    }];
    let source = |name: &str, source: StackSource| StackLayer {
        name: name.into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source,
    };
    manifest.stack = vec![
        source(
            "Valley",
            StackSource::Generator {
                graph: "highlands.terraingen.ron".into(),
            },
        ),
        source(
            "Road",
            StackSource::Spline {
                spline: "road.spline.ron".into(),
            },
        ),
        source(
            "Ground",
            StackSource::Rules {
                rules: "highlands.rules.ron".into(),
            },
        ),
        source(
            "Forest",
            StackSource::Scatter {
                scatter: "forest.scatter.ron".into(),
            },
        ),
    ];
    asset.manifest = manifest;
    asset.save(&manifest_path).unwrap();
    let started = std::time::Instant::now();
    let built = build_tiles(
        &manifest_path,
        graph.world_size,
        graph.height_range,
        Hashes::Update,
    )
    .unwrap();
    println!(
        "built {} tiles in {:.1} s",
        built.tiles,
        started.elapsed().as_secs_f32()
    );

    // Where the walker starts: on the road, near the south end.
    let start = road.points[21];
    println!(
        "walker start: ({:.1}, {:.1}, {:.1}) in the terrain's corner frame",
        start[0], start[1], start[2]
    );
    println!(
        "in the level (terrain centred on the origin): ({:.1}, {:.1}, {:.1})",
        start[0] - 4096.0,
        start[1],
        start[2] - 4096.0
    );
    let road_model = road.mesh([-4096.0, 0.0, -4096.0]).unwrap();
    write(
        &dir.join("models/road.glb"),
        &ackee_asset::export_glb(&road_model),
    );
}
