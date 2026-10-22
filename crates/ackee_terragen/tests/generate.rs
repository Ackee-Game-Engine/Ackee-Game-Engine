//! Generator graphs written into terrains (51b) and scattering over them (51e).

use ackee_terragen::apply::{AssetGround, apply_scatter};
use ackee_terragen::generate;
use ackee_terragen::graph::{Graph, Images};
use ackee_terragen::scatter::Scatter;
use ackee_terragen::spline::Frame;
use ackee_terrain::{CELL_RESOLUTION, TerrainLayer, VERTEX_RESOLUTION};

const GRAPH: &str = r#"(
    seed: 5,
    world_size: 768.0,
    height_range: 250.0,
    tiles: (3, 2),
    nodes: [
        (name: "base", op: Fbm(frequency: 3.0, octaves: 6)),
        (name: "peaks", op: Ridged(frequency: 2.0, octaves: 5)),
        (name: "island", op: IslandFalloff(radius: 0.25, power: 1.5)),
        (name: "mix", op: Lerp(a: "base", b: "peaks", t: "island")),
        (name: "land", op: Multiply(a: "mix", b: "island")),
        (name: "warped", op: DomainWarp(input: "land", frequency: 3.0, strength: 0.01, curl: true)),
        (name: "eroded", op: HydraulicErosion(input: "warped", settings: (iterations: 30))),
        (name: "settled", op: ThermalErosion(input: "eroded", iterations: 8, angle: 38.0)),
        (name: "flow", op: FlowAccumulation(input: "settled")),
        (name: "rivers", op: RiverCarve(input: "settled", threshold: 0.75, depth: 0.004)),
        (name: "steep", op: Slope(input: "rivers", min: 40.0, max: 90.0)),
        (name: "worn", op: Wear(before: "warped", eroded: "eroded")),
        (name: "lush", op: Height(input: "rivers", min: 0.05, max: 0.4, blend: 0.05)),
        (name: "biomes", op: Biomes(height: "rivers", moisture: "flow", table: (biomes: [
            (name: "wetland", moisture: (0.7, 1.0)),
            (name: "forest", altitude: (0.0, 0.45)),
            (name: "highland"),
        ]))),
    ],
    outputs: (
        height: "rivers",
        splat: [(layer: 1, mask: "worn"), (layer: 2, mask: "steep")],
        density: Some("lush"),
        biome: Some("biomes"),
    ),
)"#;

fn layers() -> Vec<TerrainLayer> {
    ["grass", "gravel", "rock"].map(TerrainLayer::new).to_vec()
}

#[test]
fn a_seed_gives_byte_identical_tiles_every_run() {
    let graph = Graph::parse(GRAPH).unwrap();
    let a = generate(&graph, &Images::new(), layers()).unwrap();
    let b = generate(&graph, &Images::new(), layers()).unwrap();
    assert_eq!(a.asset.manifest.hashes, b.asset.manifest.hashes);
    assert_eq!(a.biome, b.biome);
    let biome = a.biome.unwrap();
    assert!(
        (0..3).all(|i| biome.data.contains(&i)),
        "every biome appears"
    );
    a.asset.check_seams().unwrap();
}

/// Every field of every tile, evaluated a tile at a time with only the margins its nodes
/// reach, is bit for bit the same field cut from the whole terrain evaluated at once. A seam
/// anywhere (a node that saw a different neighbourhood, water routed over a tile alone, a
/// float that rounds by where a region starts) breaks it.
#[test]
fn a_tile_evaluated_alone_matches_the_same_tile_evaluated_with_its_neighbours() {
    use ackee_terragen::{Mode, Rect};
    use std::sync::Arc;
    let mut graph = Graph::parse(GRAPH).unwrap();
    graph.outputs.flow = Some("flow".into());
    let images = Arc::new(Images::new());
    let whole = graph.prepare_with(images.clone(), Mode::Whole).unwrap();
    let tiled = graph.prepare_with(images, Mode::Tiled).unwrap();
    assert!(whole.is_whole() && !tiled.is_whole());
    for z in 0..graph.tiles.1 {
        for x in 0..graph.tiles.0 {
            let (a, b) = (whole.tile(x, z).unwrap(), tiled.tile(x, z).unwrap());
            assert_eq!(a.height, b.height, "tile ({x}, {z}): heights");
            assert_eq!(a.splat, b.splat, "tile ({x}, {z}): splat masks");
            assert_eq!(a.density, b.density, "tile ({x}, {z}): density");
            assert_eq!(a.biome, b.biome, "tile ({x}, {z}): biomes");
            assert_eq!(a.flow, b.flow, "tile ({x}, {z}): flow");
        }
    }
    // Any region, not only a tile: one straddling four tiles' corner.
    let corner = Rect::new(200, 200, 120, 90);
    assert_eq!(
        whole.region(corner).unwrap().height,
        tiled.region(corner).unwrap().height
    );

    // The generated terrain is the whole evaluation, quantized: its tiles meet exactly, and the
    // samples either side of every edge are the whole terrain's.
    let generated = generate(&graph, &Images::new(), layers()).unwrap().asset;
    generated.check_seams().unwrap();
    let all = whole.region(graph.terrain_rect()).unwrap().height;
    for (x, z) in generated.manifest.tile_coords() {
        let tile = generated.tile(x, z);
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let (gx, gz) = (x * CELL_RESOLUTION + column, z * CELL_RESOLUTION + row);
                assert_eq!(
                    tile.height(column, row),
                    ackee_terragen::quantize(all.get(gx as usize, gz as usize)),
                    "tile ({x}, {z}) at ({column}, {row})"
                );
            }
        }
    }
}

/// Rivers do not stop at tile edges: water routed down a slope keeps all it gathered as it
/// crosses into the next tile. Along every drainage path that crosses a tile edge the flow
/// never falls, which routing each tile on its own (as the generator once did) breaks: there a
/// stream starts again from nothing on the far side.
#[test]
fn rivers_carry_on_across_tile_edges() {
    use ackee_terragen::hydrology::{Drainage, flow_accumulation};
    let mut graph = Graph::parse(GRAPH).unwrap();
    graph.outputs.flow = Some("flow".into());
    let prepared = graph.prepare(&Images::new()).unwrap();
    let terrain = graph.terrain_rect();
    let fields = prepared.fields(terrain, &["settled", "flow"]).unwrap();
    let (settled, flow) = (&fields["settled"], &fields["flow"]);
    let drainage = Drainage::of(settled);
    let tile_of = |i: usize| {
        let (x, z) = (i % settled.width, i / settled.width);
        let cell = CELL_RESOLUTION as usize;
        (x.saturating_sub(1) / cell, z.saturating_sub(1) / cell)
    };
    // Each drainage step that crosses from one tile into another, on a stream big enough to
    // matter.
    let crossings: Vec<(usize, usize)> = (0..settled.data.len())
        .filter_map(|i| {
            let j = drainage.receiver[i];
            (j != u32::MAX && tile_of(i) != tile_of(j as usize) && flow.data[i] > 0.6)
                .then_some((i, j as usize))
        })
        .collect();
    assert!(
        crossings.len() > 5,
        "{} streams cross a tile edge",
        crossings.len()
    );
    for &(i, j) in &crossings {
        assert!(
            flow.data[j] >= flow.data[i],
            "a stream loses water crossing a tile edge: {} to {}",
            flow.data[i],
            flow.data[j]
        );
    }
    // Routing each tile alone fails the same check, so it can catch the seam.
    let alone: Vec<f32> = {
        let mut out = vec![0.0f32; settled.data.len()];
        for (x, z) in (0..graph.tiles.1).flat_map(|z| (0..graph.tiles.0).map(move |x| (x, z))) {
            let tile = ackee_terragen::Rect::tile(x, z);
            let local = flow_accumulation(&settled.window(tile));
            for row in 0..tile.height {
                for column in 0..tile.width {
                    let i = (tile.z as usize + row) * settled.width + tile.x as usize + column;
                    out[i] = local.get(column, row);
                }
            }
        }
        out
    };
    assert!(
        crossings.iter().any(|&(i, j)| alone[j] < alone[i]),
        "routing each tile alone should lose water at the edges"
    );
}

/// The bytes a seed gives are pinned here, so a change in how terrain is generated (or a
/// platform whose floats differ: these tests run on Windows and Linux) shows as a failure. If
/// generation changed on purpose, put the new hash here and say why in the commit.
const PINNED: &str = "290c61a46f4179b5";

fn terrain_hash(asset: &ackee_terrain::TerrainAsset) -> String {
    let mut bytes = Vec::new();
    for (x, z) in asset.manifest.tile_coords() {
        bytes.extend(asset.tile(x, z).encode());
    }
    format!("{:016x}", ackee_vfs::content_hash(&bytes))
}

#[test]
fn the_same_tiles_on_every_platform_and_at_any_thread_count() {
    let graph = Graph::parse(GRAPH).unwrap();
    let generated = generate(&graph, &Images::new(), layers()).unwrap();
    let hash = terrain_hash(&generated.asset);
    if std::env::var_os("ACKEE_TERRAGEN_CHILD").is_some() {
        println!("TERRAIN {hash}");
        return;
    }
    assert_eq!(
        hash, PINNED,
        "the generated tiles' hash changed: on purpose, or this platform's floats differ"
    );
    // The same again in processes with one worker and with four: `ackee_core::tasks` reads
    // `ACKEE_THREADS` once per process.
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "the_same_tiles_on_every_platform_and_at_any_thread_count",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_TERRAGEN_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("TERRAIN "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("TERRAIN ").trim(),
            hash,
            "with ACKEE_THREADS={threads}"
        );
    }
}

#[test]
fn a_scatter_is_the_same_across_runs_and_threads_and_respects_the_ground() {
    let graph = Graph::parse(GRAPH).unwrap();
    let generated = generate(&graph, &Images::new(), layers()).unwrap();
    let frame = Frame {
        spacing: graph.spacing(),
        height_range: graph.height_range,
    };
    let scatter = Scatter::parse(
        r#"(seed: 9, cell: 48.0, layers: [
            (name: "pines", place: Tree(0), radius: 5.0, slope: Some((0.0, 30.0)), biomes: [1]),
            (name: "boulders", place: Prefab("prefabs/boulder.prefab.ron"), radius: 3.0, density: 0.3, slope: Some((20.0, 60.0)), tilt: 15.0,
             impostor: Some((distance: 120.0, fade: 10.0))),
            (name: "ferns", place: Tree(1), radius: 1.5, runtime: true, biomes: [0, 1]),
        ])"#,
    )
    .unwrap();
    let mut a = generated.asset.clone();
    let mut b = generated.asset.clone();
    let first =
        apply_scatter(&scatter, &mut a, frame, generated.biome.as_ref(), &[], None).unwrap();
    let second =
        apply_scatter(&scatter, &mut b, frame, generated.biome.as_ref(), &[], None).unwrap();
    assert_eq!(first, second);
    assert_eq!(a.manifest.hashes, b.manifest.hashes);
    assert!(first.trees > 50, "{} trees", first.trees);
    assert!(!first.props.is_empty());
    // Every boulder carries its layer's impostor (Phase 51g), for the scene it is placed in.
    assert!(first.props.iter().all(|p| {
        p.impostor
            .is_some_and(|i| i.distance == 120.0 && i.fade == 10.0 && i.shadows)
    }));
    // The ferns are left for the game: counted as a layer, and none of them written as a tree
    // (writing the tiles never makes their points; the parallel pass below does).
    assert_eq!(first.runtime, 1);
    assert!(
        a.manifest
            .tile_coords()
            .all(|(x, z)| a.tile(x, z).trees().iter().all(|t| t.layer != 1))
    );

    // One thread, cell by cell, gives the same points as the parallel pass.
    let ground = AssetGround {
        asset: &generated.asset,
        frame,
        biome: generated.biome.as_ref(),
    };
    let area = [0.0, 0.0, 768.0, 512.0];
    let parallel = scatter.points_in(area, &ground, &[], true);
    let serial: Vec<_> = scatter
        .cells_in(area)
        .into_iter()
        .flat_map(|cell| scatter.cell_points(cell, &ground, &[], true))
        .filter(|p| p.x < 768.0 && p.z < 512.0)
        .collect();
    assert_eq!(parallel, serial);
    assert!(parallel.iter().any(|p| p.layer == 2), "the ferns grow");

    // Pines stand only where the ground is gentle and the biome is forest.
    use ackee_terragen::scatter::GroundSample;
    for p in parallel.iter().filter(|p| p.layer == 0) {
        assert!(ground.slope(p.x, p.z) <= 30.0);
        assert_eq!(ground.biome(p.x, p.z), Some(1));
    }

    // Scattering again over one corner leaves the trees elsewhere as they were.
    let before = a.clone();
    let corner = [0.0, 0.0, 96.0, 96.0];
    apply_scatter(
        &scatter,
        &mut a,
        frame,
        generated.biome.as_ref(),
        &[(48.0, 48.0, 20.0)],
        Some(corner),
    )
    .unwrap();
    for (x, z) in a.manifest.tile_coords().filter(|&t| t != (0, 0)) {
        assert_eq!(a.tile(x, z).trees(), before.tile(x, z).trees());
    }
}
