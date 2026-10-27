//! Phase 79a: point graphs, seeded per cell.

use ackee_pcg::sources::Placed;
use ackee_pcg::{
    CellOutput, Heightfield, Library, Op, Place, Plane, PointGraph, Polyline, Run, cells_in,
    hash_cells,
};

/// Rolling ground over 0..512 m, from integers only (the same on every machine).
fn hills() -> Heightfield {
    let n = 257;
    let heights = (0..n * n)
        .map(|i| {
            let (x, z) = ((i % n) as i32, (i / n) as i32);
            ((x * 7 + z * 13) % 17) as f32 * 0.05 + ((x / 16 + z / 16) % 5) as f32 * 0.3
        })
        .collect();
    let biome = (0..n * n)
        .map(|i| (((i % n) / 64 + (i / n) / 64) % 3) as f32)
        .collect();
    Heightfield {
        origin: [0.0, 0.0],
        spacing: 2.0,
        size: (n, n),
        heights,
        attributes: [("biome".to_string(), biome)].into_iter().collect(),
    }
}

/// Every kind of node but the subgraphs.
const FOREST: &str = r#"(seed: 11, cell: 32.0, nodes: [
    (id: "ground", op: Surface(radius: 3.0)),
    (id: "biome", op: Sample(attributes: ["biome"]), inputs: ["ground"]),
    (id: "woods", op: Filter(attribute: "biome", min: 0.0, max: 1.0), inputs: ["biome"]),
    (id: "gentle", op: Filter(attribute: "slope", min: 0.0, max: 40.0), inputs: ["woods"]),
    (id: "patches", op: Noise(attribute: "n", scale: 40.0, octaves: 3), inputs: ["gentle"]),
    (id: "dense", op: Density(attribute: Some("n"), multiply: 1.5), inputs: ["patches"]),
    (id: "thin", op: Thin, inputs: ["dense"]),
    (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.8, 1.3), tilt: 4.0), inputs: ["thin"]),
    (id: "trees", op: Spawn(place: [Prefab("prefabs/pine.prefab.ron"), Prefab("prefabs/fir.prefab.ron")]), inputs: ["turn"]),
    (id: "grid", op: Grid(spacing: 4.0, jitter: 0.8)),
    (id: "clear", op: Difference(radius: 2.5), inputs: ["grid", "thin"]),
    (id: "stones", op: Noise(attribute: "s", scale: 12.0), inputs: ["clear"]),
    (id: "rocky", op: Filter(attribute: "s", min: 0.62, max: 1.0), inputs: ["stones"]),
    (id: "spread", op: Prune(radius: 5.0), inputs: ["rocky"]),
    (id: "rocks", op: Spawn(place: [Mesh("models/rock.glb")]), inputs: ["spread"]),
])"#;

fn forest() -> PointGraph {
    PointGraph::parse(FOREST).unwrap()
}

fn run<'a>(
    graph: &'a PointGraph,
    ground: &'a dyn ackee_pcg::Ground,
    library: &'a Library,
) -> Run<'a> {
    Run {
        graph,
        seed: graph.seed,
        ground,
        library,
        bounds: None,
    }
}

fn instances(cells: &[CellOutput]) -> usize {
    cells.iter().map(|c| c.instances.len()).sum()
}

/// The same graph and seed give byte-identical output on every run, at any thread count, and
/// on every machine: the hash below was made on Windows (x86-64); every transcendental the
/// graph uses is `libm`'s and the rest is IEEE-754's four operations, so another machine gives
/// the same bits.
#[test]
fn the_same_graph_and_seed_give_byte_identical_output_on_every_machine() {
    let (graph, ground, library) = (forest(), hills(), Library::default());
    let cells = cells_in(graph.cell, [0.0, 0.0, 256.0, 256.0]);
    assert_eq!(cells.len(), 64);
    let on = |threads: usize| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| run(&graph, &ground, &library).cells_cpu(&cells).unwrap())
    };
    let one = on(1);
    let four = on(4);
    assert_eq!(one, four);
    assert_eq!(one, on(4), "the same every run");
    let trees = one
        .iter()
        .flat_map(|c| &c.instances)
        .filter(|i| matches!(i.place, Place::Prefab(_)))
        .count();
    let rocks = instances(&one) - trees;
    assert!(trees > 300 && rocks > 50, "{trees} trees, {rocks} rocks");
    // Both prefabs are picked.
    assert!(
        one.iter()
            .flat_map(|c| &c.instances)
            .any(|i| i.place == Place::Prefab("prefabs/fir.prefab.ron".into()))
    );
    let hash = hash_cells(&one);
    eprintln!("forest hash {hash:#018x}, {trees} trees, {rocks} rocks");
    assert_eq!(hash, PINNED_FOREST_HASH, "the forest's bytes changed");
}

const PINNED_FOREST_HASH: u64 = 0xb268_a053_c256_92eb;

/// Changing the ground in one cell changes only that cell; moving a volume's edge changes only
/// the cells it crosses.
#[test]
fn editing_one_cell_leaves_its_neighbours_byte_identical() {
    let (graph, library) = (forest(), Library::default());
    let cells = cells_in(graph.cell, [0.0, 0.0, 160.0, 160.0]);
    let before = run(&graph, &hills(), &library).cells_cpu(&cells).unwrap();
    // A pit dug in cell (2, 2): 64..96 m.
    let mut dug = hills();
    for z in 33..47 {
        for x in 33..47 {
            dug.heights[z * 257 + x] -= 6.0;
        }
    }
    let after = run(&graph, &dug, &library).cells_cpu(&cells).unwrap();
    for (a, b) in before.iter().zip(&after) {
        if a.cell == (2, 2) {
            assert_ne!(a.to_bytes(), b.to_bytes(), "the dug cell changed");
        } else {
            assert_eq!(a.to_bytes(), b.to_bytes(), "cell {:?} moved", a.cell);
        }
    }
    // A volume covering the first two columns of cells, then grown into the third: the first
    // two are unchanged.
    let bounded = |max_x: f32| {
        Run {
            bounds: Some([[0.0, -100.0, 0.0], [max_x, 100.0, 160.0]]),
            ..run(&graph, &hills(), &library)
        }
        .cells_cpu(&cells)
        .unwrap()
    };
    let (small, grown) = (bounded(64.0), bounded(90.0));
    for (a, b) in small.iter().zip(&grown) {
        if a.cell.0 < 2 {
            assert_eq!(a, b, "cell {:?}", a.cell);
        }
        assert!(a.instances.iter().all(|i| i.position[0] <= 64.0));
    }
    assert!(instances(&grown) > instances(&small));
    // A cell is the same evaluated alone as among its neighbours.
    let alone = run(&graph, &hills(), &library).cell((3, 1)).unwrap();
    assert_eq!(Some(&alone), before.iter().find(|c| c.cell == (3, 1)));
}

#[test]
fn filters_prune_and_differences_hold() {
    let (graph, ground, library) = (forest(), hills(), Library::default());
    let cells = cells_in(graph.cell, [0.0, 0.0, 128.0, 128.0]);
    let out = run(&graph, &ground, &library).cells_cpu(&cells).unwrap();
    for cell in &out {
        let rocks: Vec<_> = cell
            .instances
            .iter()
            .filter(|i| matches!(i.place, Place::Mesh(_)))
            .collect();
        let trees: Vec<_> = cell
            .instances
            .iter()
            .filter(|i| matches!(i.place, Place::Prefab(_)))
            .collect();
        for (k, a) in rocks.iter().enumerate() {
            for b in &rocks[k + 1..] {
                let d = (0..3)
                    .map(|i| (a.position[i] - b.position[i]).powi(2))
                    .sum::<f32>()
                    .sqrt();
                assert!(d >= 5.0, "rocks {d} m apart in {:?}", cell.cell);
            }
            for t in &trees {
                let d = (0..3)
                    .map(|i| (a.position[i] - t.position[i]).powi(2))
                    .sum::<f32>()
                    .sqrt();
                assert!(d >= 2.5, "a rock {d} m from a tree");
            }
        }
        // Trees only in biomes 0 and 1, and every instance in its own cell.
        for t in &trees {
            let biome = ground_biome(&ground, t.position[0], t.position[2]);
            assert!(biome <= 1.0, "a tree in biome {biome}");
            assert!(t.scale >= 0.8 * 0.999 && t.scale <= 1.3 * 1.001);
            assert!(t.tilt <= 4f32.to_radians() + 1e-6);
            let size = graph.cell;
            assert_eq!(
                (
                    (t.position[0] / size).floor() as i32,
                    (t.position[2] / size).floor() as i32
                ),
                cell.cell
            );
        }
    }
}

fn ground_biome(ground: &Heightfield, x: f32, z: f32) -> f32 {
    use ackee_pcg::Ground;
    ground.attribute("biome", x, z).unwrap()
}

/// Points from a terrain spline (Phase 51's roads and paths, through `SplinePath`), a volume and
/// a mesh's surface.
#[test]
fn splines_volumes_and_meshes_are_sources() {
    let road = ackee_terragen::spline::Spline::parse(
        r#"(points: [(0.0, 0.0, 10.0), (60.0, 0.0, 10.0), (120.0, 0.0, 40.0)], width: 4.0, mode: Flatten)"#,
    )
    .unwrap();
    let mut library = Library::default();
    library.splines.insert(
        "road.spline.ron".into(),
        Box::new(Placed {
            spline: road.clone(),
            origin: [100.0, 0.0, 100.0],
        }),
    );
    library.splines.insert(
        "fence.spline.ron".into(),
        Box::new(Polyline(vec![[0.0, 2.0, 0.0], [0.0, 2.0, 90.0]])),
    );
    // A ramp of two triangles, 20 × 20 m, rising 10 m.
    library.meshes.insert(
        "ramp.glb".into(),
        vec![
            [[0.0, 0.0, 0.0], [0.0, 10.0, 20.0], [20.0, 0.0, 0.0]],
            [[20.0, 0.0, 0.0], [0.0, 10.0, 20.0], [20.0, 10.0, 20.0]],
        ],
    );
    let graph = PointGraph::parse(
        r#"(seed: 5, cell: 32.0, nodes: [
            (id: "avenue", op: Spline(spline: "road.spline.ron", spacing: 6.0, offset: 5.0, jitter: 0.5)),
            (id: "lamps", op: Spawn(place: [Prefab("prefabs/lamp.prefab.ron")]), inputs: ["avenue"]),
            (id: "posts", op: Spline(spline: "fence.spline.ron", spacing: 3.0)),
            (id: "fence", op: Spawn(place: [Prefab("prefabs/post.prefab.ron")]), inputs: ["posts"]),
            (id: "motes", op: Volume(min: (300.0, 5.0, 300.0), max: (340.0, 15.0, 330.0), spacing: 5.0, jitter: 0.5)),
            (id: "glow", op: Spawn(place: [Mesh("models/mote.glb")]), inputs: ["motes"]),
            (id: "pebbles", op: Mesh(mesh: "ramp.glb", spacing: 1.0, at: (400.0, 0.0, 400.0))),
            (id: "steep", op: Filter(attribute: "slope", min: 20.0, max: 30.0), inputs: ["pebbles"]),
            (id: "scree", op: Spawn(place: [Mesh("models/pebble.glb")]), inputs: ["steep"]),
        ])"#,
    )
    .unwrap();
    let ground = Plane(0.0);
    let cells = cells_in(graph.cell, [-32.0, -32.0, 448.0, 448.0]);
    let out = run(&graph, &ground, &library).cells_cpu(&cells).unwrap();
    let all: Vec<_> = out.iter().flat_map(|c| &c.instances).collect();
    let of = |path: &str| all.iter().filter(|i| i.place.path() == path).count();
    // The road is about 127 m: two rows every 6 m.
    let lamps = of("prefabs/lamp.prefab.ron");
    assert!((38..=44).contains(&lamps), "{lamps} lamps");
    // The fence: 90 m every 3 m, on the ground (the plane), not at the polyline's height.
    assert_eq!(of("prefabs/post.prefab.ron"), 30);
    // The volume: 8 × 2 × 6 lattice points.
    assert_eq!(of("models/mote.glb"), 96);
    assert!(
        all.iter()
            .filter(|i| i.place.path() == "models/mote.glb")
            .all(|i| i.position[1] > 3.0 && i.position[1] < 17.0)
    );
    // About 400 m² of ramp at a slope of atan(10/20) = 26.6°.
    let scree = of("models/pebble.glb");
    assert!((330..=470).contains(&scree), "{scree} pebbles");
    // Each point is in exactly one cell, so none is placed twice.
    let mut keys: Vec<u64> = all.iter().map(|i| i.key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), all.len());
    // The same graph again is the same bytes.
    assert_eq!(
        out,
        run(&graph, &ground, &library).cells_cpu(&cells).unwrap()
    );
}

/// A subgraph scatters a cluster round each point (literal pattern copied onto targets), and a
/// loop grows rings outwards, each iteration from the last's output.
#[test]
fn subgraphs_and_loops() {
    let cluster = PointGraph::parse(
        r#"(nodes: [
            (id: "in", op: Input),
            (id: "ring", op: Literal(points: [(2.0, 0.0, 0.0), (-2.0, 0.0, 0.0), (0.0, 0.0, 2.0), (0.0, 0.0, -2.0)])),
            (id: "copied", op: Copy, inputs: ["ring", "in"]),
            (id: "small", op: Transform(scale: (0.4, 0.6)), inputs: ["copied"]),
            (id: "bushes", op: Spawn(place: [Prefab("prefabs/bush.prefab.ron")]), inputs: ["small"]),
        ], output: Some("small"))"#,
    )
    .unwrap();
    let grow = PointGraph::parse(
        r#"(nodes: [
            (id: "in", op: Input),
            (id: "out", op: Transform(offset: (3.0, 0.0, 0.0)), inputs: ["in"]),
            (id: "stone", op: Spawn(place: [Prefab("prefabs/stone.prefab.ron")]), inputs: ["out"]),
        ], output: Some("out"))"#,
    )
    .unwrap();
    let mut library = Library::default();
    library.graphs.insert("cluster.pcg.ron".into(), cluster);
    library.graphs.insert("grow.pcg.ron".into(), grow);
    let graph = PointGraph::parse(
        r#"(seed: 2, cell: 64.0, nodes: [
            (id: "trees", op: Surface(radius: 16.0)),
            (id: "around", op: Subgraph(graph: "cluster.pcg.ron"), inputs: ["trees"]),
            (id: "path", op: Loop(graph: "grow.pcg.ron", times: 3), inputs: ["trees"]),
            (id: "last", op: Filter(attribute: "iteration", min: 2.0, max: 2.0), inputs: ["path"]),
            (id: "cairns", op: Spawn(place: [Prefab("prefabs/cairn.prefab.ron")]), inputs: ["last"]),
        ])"#,
    )
    .unwrap();
    let ground = Plane(1.0);
    let cells = cells_in(graph.cell, [0.0, 0.0, 128.0, 128.0]);
    let out = run(&graph, &ground, &library).cells_cpu(&cells).unwrap();
    let all: Vec<_> = out.iter().flat_map(|c| &c.instances).collect();
    let of = |path: &str| {
        all.iter()
            .filter(|i| i.place.path() == path)
            .cloned()
            .collect::<Vec<_>>()
    };
    let (bushes, stones, cairns) = (
        of("prefabs/bush.prefab.ron"),
        of("prefabs/stone.prefab.ron"),
        of("prefabs/cairn.prefab.ron"),
    );
    assert!(cairns.len() > 10, "{}", cairns.len());
    assert_eq!(
        bushes.len(),
        cairns.len() * 4,
        "four bushes round each tree"
    );
    assert_eq!(stones.len(), cairns.len() * 3, "one stone each iteration");
    // Every bush is 2 m (times its tree's scale) from a cairn's tree, which is 9 m behind it.
    for bush in &bushes {
        let near = cairns.iter().any(|c| {
            let (dx, dz) = (
                bush.position[0] - (c.position[0] - 9.0),
                bush.position[2] - c.position[2],
            );
            ((dx * dx + dz * dz).sqrt() - 2.0).abs() < 1e-3
        });
        assert!(near, "{bush:?}");
    }
    // Each copy has a key of its own.
    let mut keys: Vec<u64> = all.iter().map(|i| i.key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), all.len());
}

/// A graph read from files: subgraphs, splines and meshes beside it.
#[test]
fn a_graph_and_what_it_names_load_from_beside_it() {
    let dir = std::env::temp_dir().join(format!("ackee-pcg-load-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("main.pcg.ron"),
        r#"(nodes: [
            (id: "line", op: Spline(spline: "path.spline.ron", spacing: 2.0)),
            (id: "sub", op: Subgraph(graph: "sub.pcg.ron"), inputs: ["line"]),
        ])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("sub.pcg.ron"),
        r#"(nodes: [(id: "in", op: Input), (id: "s", op: Spawn(place: [Prefab("p.prefab.ron")]), inputs: ["in"])], output: Some("in"))"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("path.spline.ron"),
        r#"(points: [(1.0, 0.0, 1.0), (21.0, 0.0, 1.0)], width: 2.0, mode: Flatten)"#,
    )
    .unwrap();
    let (graph, library) = ackee_pcg::load(&dir.join("main.pcg.ron")).unwrap();
    assert!(library.graphs.contains_key("sub.pcg.ron"));
    let out = run(&graph, &Plane(0.0), &library).cell((0, 0)).unwrap();
    assert_eq!(out.instances.len(), 10);
    // A graph that runs itself is refused, not followed for ever.
    std::fs::write(
        dir.join("sub.pcg.ron"),
        r#"(nodes: [(id: "in", op: Input), (id: "again", op: Subgraph(graph: "sub.pcg.ron"), inputs: ["in"])], output: Some("again"))"#,
    )
    .unwrap();
    let (graph, library) = ackee_pcg::load(&dir.join("main.pcg.ron")).unwrap();
    let error = run(&graph, &Plane(0.0), &library).cell((0, 0)).unwrap_err();
    assert!(error.contains("nest"), "{error}");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(graph.nodes[0].op, Op::Spline { .. }));
}

/// Phase 78's level-design spline is a source too: one polyline per Bézier segment, from
/// control point to control point.
#[test]
fn a_level_design_spline_is_a_source() {
    use ackee_core::math::DVec3;
    use ackee_geometry::spline::{Spline, SplinePoint};
    use ackee_pcg::sources::SplinePath;

    let points = vec![
        SplinePoint::at(DVec3::new(0.0, 0.0, 0.0)),
        SplinePoint::at(DVec3::new(10.0, 0.0, 0.0)),
        SplinePoint::at(DVec3::new(10.0, 0.0, 10.0)),
    ];
    let spline = Spline::new(points, false).unwrap();
    let pieces = spline.pieces();
    assert_eq!(pieces.len(), 2);
    assert_eq!(pieces[0].first(), Some(&[0.0, 0.0, 0.0]));
    assert_eq!(pieces[0].last(), Some(&[10.0, 0.0, 0.0]));
    assert_eq!(pieces[1].first(), Some(&[10.0, 0.0, 0.0]));
    assert_eq!(pieces[1].last(), Some(&[10.0, 0.0, 10.0]));
}
