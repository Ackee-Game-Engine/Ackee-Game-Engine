//! Makes the highlands sample's generated assets (Phase 51j): the pine and fern models, the
//! river network and the road along the valley (both surveyed from the generator graph), the
//! main river's water, and the terrain manifest with its layer stack and the hashes of the
//! tiles it builds.
//!
//! ```text
//! cargo run --release -p ackee_terragen --example make_highlands_assets
//! ```
//!
//! Every model here is made from code, so it is CC0 like the rest of the sample. The tiles it
//! builds are not committed; the manifest's hashes are, and the cook checks the tiles it builds
//! against them. The road is not a model either: the scene draws `terrain/road.spline.ron`,
//! which the engine lays along the curve when the scene loads.
//!
//! With `ACKEE_HIGHLANDS_PREVIEW=<file.png>` it also writes a shaded relief of the built terrain
//! with its rivers and road, for a look before the sample is run.

use std::path::{Path, PathBuf};

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_core::math::Mat4;
use ackee_terragen::build::{Hashes, build_tiles};
use ackee_terragen::graph::{Graph, Images};
use ackee_terragen::spline::{RiverSettings, Spline, SplineMesh, SplineMode, graph_rivers};
use ackee_terrain::stack::{StackBlend, StackLayer, StackSource};
use ackee_terrain::{CELL_RESOLUTION, TerrainAsset, TerrainLayer, TerrainManifest};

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

/// A pine: a trunk and three tiers of needles; `segments` sets how round it is. One primitive
/// (foliage draws a model's first), coloured from a two-colour palette: bark on the left half,
/// needles on the right.
fn pine(segments: u32) -> ModelData {
    let mut tree = frustum(segments.min(6), 0.28, 0.0, 0.18, 3.0);
    tree.uvs.fill([0.25, 0.5]);
    for (r, y0, y1) in [(2.6, 2.0, 6.5), (2.0, 4.8, 9.0), (1.3, 7.4, 11.5)] {
        let tier = frustum(segments, r, y0, 0.0, y1);
        let base = tree.positions.len() as u32;
        tree.positions.extend(tier.positions);
        tree.normals.extend(tier.normals);
        tree.uvs
            .extend(std::iter::repeat_n([0.75, 0.5], tier.uvs.len()));
        tree.indices.extend(tier.indices.iter().map(|i| i + base));
    }
    // Sixteen texels square, so every mip but the last keeps the two colours apart.
    let (bark, needles) = ([75u8, 54, 37], [36u8, 74, 40]);
    let mut palette = Vec::with_capacity(16 * 16 * 4);
    for _ in 0..16 {
        for x in 0..16 {
            let c = if x < 8 { bark } else { needles };
            palette.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let mut model = model(vec![(tree, [1.0, 1.0, 1.0])]);
    model
        .images
        .push(ackee_asset::TextureData::Image(ackee_asset::ImageData {
            width: 16,
            height: 16,
            rgba8: palette,
        }));
    model.materials[0].base_color_texture = Some(ackee_asset::TextureRef::new(0));
    model
}

/// A fern: a low spray of fronds as one cone.
fn fern() -> ModelData {
    model(vec![(frustum(7, 0.7, 0.0, 0.05, 0.6), [0.13, 0.32, 0.1])])
}

/// A curve's x at `z` (its polyline's nearest point along Z).
fn x_at(line: &[[f32; 3]], z: f32) -> Option<f32> {
    line.iter()
        .min_by(|a, b| (a[2] - z).abs().total_cmp(&(b[2] - z).abs()))
        .filter(|p| (p[2] - z).abs() < 200.0)
        .map(|p| p[0])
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

    // The valley as the generator gives it, its water routed over the whole of it.
    let graph_path = dir.join("terrain/highlands.terraingen.ron");
    let graph = Graph::parse(&std::fs::read_to_string(&graph_path).unwrap()).unwrap();
    let started = std::time::Instant::now();
    let prepared = graph.prepare(&Images::new()).unwrap();
    println!(
        "evaluated the graph over the whole valley in {:.1} s",
        started.elapsed().as_secs_f32()
    );
    let ground = prepared
        .fields(graph.terrain_rect(), &["ground"])
        .unwrap()
        .remove("ground")
        .unwrap();
    let spacing = graph.spacing();
    let metres = |x: f32, z: f32| {
        ackee_terragen::graph::bilinear(&ground, x / spacing, z / spacing) * graph.height_range
    };

    // The river network: the streams that gather the most water, as splines
    // carving their channels and laying gravel on their banks.
    let mut rivers = graph_rivers(
        &prepared,
        "worn",
        RiverSettings {
            threshold: 0.75,
            width: 10.0,
            depth: 2.0,
            min_length: 1500.0,
        },
    )
    .unwrap();
    let length = |s: &Spline| {
        s.points
            .windows(2)
            .map(|p| ((p[1][0] - p[0][0]).powi(2) + (p[1][2] - p[0][2]).powi(2)).sqrt())
            .sum::<f32>()
    };
    // The main river first: the one that runs furthest down the valley floor (the tributaries
    // come down from the mountains to join it), then the longest of the rest.
    let on_floor = |s: &Spline| {
        s.points
            .iter()
            .filter(|p| (p[0] - 4096.0).abs() < 300.0)
            .count()
    };
    rivers.sort_by(|a, b| {
        on_floor(b)
            .cmp(&on_floor(a))
            .then(length(b).total_cmp(&length(a)))
    });
    assert!(!rivers.is_empty(), "the valley has no river");
    rivers[1..].sort_by(|a, b| length(b).total_cmp(&length(a)));
    rivers.truncate(3);
    for (i, river) in rivers.iter_mut().enumerate() {
        river.paint = Some((1, 3.0));
        river.falloff = 8.0;
        // Whole decimetres and metres, so the file reads.
        for p in &mut river.points {
            *p = [p[0].round(), (p[1] * 10.0).round() / 10.0, p[2].round()];
        }
        let text = format!(
            "// River {i} of the highlands, traced from the generator graph's water by\n\
             // `cargo run --release -p ackee_terragen --example make_highlands_assets`: it carves\n\
             // its channel two metres deep and lays gravel along its banks.\n{}\n",
            river.to_ron()
        );
        write(
            &dir.join(format!("terrain/river_{i}.spline.ron")),
            text.as_bytes(),
        );
        println!("river {i}: {:.0} m", length(river));
    }
    let main_river = rivers[0].polyline();
    // Water down the valley floor: river 0 from where it comes down onto the floor.
    let mut floor = rivers[0].clone();
    let from = floor
        .points
        .iter()
        .rposition(|p| (p[0] - 4096.0).abs() >= 300.0)
        .map_or(0, |i| i + 1);
    floor.points.drain(..from.min(floor.points.len() - 2));
    let water = floor.water(0.8, 1.2);
    let water_text = format!(
        "// The highlands' main river (Phase 52's water along river 0's spline, from where it\n\
         // reaches the valley floor): the surface eight tenths of a metre under the curve, in\n\
         // its two-metre channel.\n{}\n",
        water.to_ron()
    );
    write(&dir.join("terrain/river.water.ron"), water_text.as_bytes());

    // The road runs north to south along the river's east bank, a little above the ground,
    // every 320 m, smoothed; where the river is not on the valley floor (a tributary coming
    // down from the mountains), it keeps to the floor's lowest line.
    let mut points = Vec::new();
    for k in 0..=24 {
        let z = 256.0 + k as f32 * 320.0;
        let x = match x_at(&main_river, z).filter(|x| (x - 4096.0).abs() < 300.0) {
            Some(x) => x + 48.0,
            None => {
                let mut best = (4096.0, f32::MAX);
                for step in -12..=12 {
                    let x = 4096.0 + step as f32 * 16.0;
                    let h = metres(x, z);
                    if h < best.1 {
                        best = (x, h);
                    }
                }
                best.0 + 48.0
            }
        };
        points.push([x, metres(x, z) + 1.0, z]);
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
            profile: Vec::new(),
            model: None,
        }),
        step: 4.0,
    };
    let road_text = format!(
        "// The road up the valley along the river's east bank, surveyed from the generator graph\n\
         // by `cargo run --release -p ackee_terragen --example make_highlands_assets`. It levels\n\
         // the ground across six metres, fades out over ten and lays gravel a metre and a half\n\
         // wider; the scene draws it (`mesh: Gltf(\"terrain/road.spline.ron\")`), a crowned\n\
         // carriageway with shoulders swept along the curve when the scene loads.\n{}\n",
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
    manifest.stack = vec![source(
        "Valley",
        StackSource::Generator {
            graph: "highlands.terraingen.ron".into(),
        },
    )];
    for i in 0..rivers.len() {
        manifest.stack.push(source(
            &format!("River {i}"),
            StackSource::Spline {
                spline: format!("river_{i}.spline.ron"),
            },
        ));
    }
    manifest.stack.extend([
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
    ]);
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
    let built = TerrainAsset::load(&manifest_path).unwrap();
    let ground_at = |x: f32, z: f32| {
        let (gx, gz) = (
            ((x / spacing).round() as u32).min(8 * CELL_RESOLUTION),
            ((z / spacing).round() as u32).min(8 * CELL_RESOLUTION),
        );
        let (tx, tz) = ((gx / CELL_RESOLUTION).min(7), (gz / CELL_RESOLUTION).min(7));
        f32::from(
            built
                .tile(tx, tz)
                .height(gx - tx * CELL_RESOLUTION, gz - tz * CELL_RESOLUTION),
        ) / 65535.0
            * graph.height_range
    };
    println!(
        "walker start: ({:.1}, {:.1}, {:.1}) in the terrain's corner frame, the ground at {:.2}",
        start[0],
        start[1],
        start[2],
        ground_at(start[0], start[2])
    );
    println!(
        "in the level (terrain centred on the origin): ({:.1}, {:.1}, {:.1})",
        start[0] - 4096.0,
        ground_at(start[0], start[2]) + 0.5,
        start[2] - 4096.0
    );

    if let Some(out) = std::env::var_os("ACKEE_HIGHLANDS_PREVIEW") {
        let size = 1024u32;
        let mut image = image::RgbImage::new(size, size);
        let scale = 8192.0 / size as f32;
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let (mx, mz) = (x as f32 * scale, y as f32 * scale);
            let h = ground_at(mx, mz);
            let dx = ground_at(mx + scale, mz) - ground_at((mx - scale).max(0.0), mz);
            let dz = ground_at(mx, mz + scale) - ground_at(mx, (mz - scale).max(0.0));
            let n = ackee_core::math::Vec3::new(-dx / (2.0 * scale), 1.0, -dz / (2.0 * scale))
                .normalize();
            let light = n
                .dot(ackee_core::math::Vec3::new(-0.5, 0.8, -0.4).normalize())
                .max(0.0);
            let t = (h / graph.height_range).clamp(0.0, 1.0);
            let base = [0.3 + 0.6 * t, 0.45 + 0.4 * t, 0.25 + 0.6 * t];
            *pixel = image::Rgb(base.map(|c| ((c * (0.3 + 0.8 * light)).min(1.0) * 255.0) as u8));
        }
        for (line, colour) in rivers
            .iter()
            .map(|r| (r.polyline(), [40u8, 90, 220]))
            .chain(std::iter::once((road.polyline(), [230u8, 200, 60])))
        {
            for p in line {
                let (x, y) = ((p[0] / scale) as u32, (p[2] / scale) as u32);
                if x < size && y < size {
                    image.put_pixel(x, y, image::Rgb(colour));
                }
            }
        }
        image.save(PathBuf::from(&out)).unwrap();
        println!("wrote a preview to {}", PathBuf::from(out).display());
    }
}
