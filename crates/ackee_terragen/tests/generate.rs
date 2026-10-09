//! Generator graphs written into terrains (51b) and scattering over them (51e).

use ackee_terragen::apply::{AssetGround, apply_scatter};
use ackee_terragen::graph::{Graph, Images};
use ackee_terragen::scatter::Scatter;
use ackee_terragen::spline::Frame;
use ackee_terragen::{generate, write_tile};
use ackee_terrain::{CELL_RESOLUTION, TerrainLayer, TileData, VERTEX_RESOLUTION};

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

#[test]
fn a_tile_evaluated_alone_matches_the_same_tile_evaluated_with_its_neighbours() {
    let graph = Graph::parse(GRAPH).unwrap();
    let whole = generate(&graph, &Images::new(), layers()).unwrap().asset;
    let fields = graph.evaluate_tile(1, 1, &Images::new()).unwrap();
    let mut alone = TileData::flat(0);
    write_tile(&fields, &mut alone);
    let together = whole.tile(1, 1);
    // Its own samples are the same; only the shared edges were taken from its −X and −Z
    // neighbours when the terrain was stitched.
    for row in 1..VERTEX_RESOLUTION {
        for column in 1..VERTEX_RESOLUTION {
            assert_eq!(
                alone.height(column, row),
                together.height(column, row),
                "({column}, {row})"
            );
            assert_eq!(alone.splat(column, row), together.splat(column, row));
        }
    }
    // And where they meet, the neighbours were close already: erosion sees past the edge.
    let left = whole.tile(0, 1);
    let worst = (0..VERTEX_RESOLUTION)
        .map(|row| {
            (i32::from(alone.height(0, row)) - i32::from(left.height(CELL_RESOLUTION, row))).abs()
        })
        .max()
        .unwrap();
    assert!(
        worst < 600,
        "the tiles disagreed by {worst} steps at their edge"
    );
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
            (name: "boulders", place: Prefab("prefabs/boulder.prefab.ron"), radius: 3.0, density: 0.3, slope: Some((20.0, 60.0)), tilt: 15.0),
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
