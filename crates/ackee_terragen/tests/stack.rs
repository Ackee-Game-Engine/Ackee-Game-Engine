//! Layer stacks (51a), splines (51c) and painting by rule (51d), evaluated into tiles.

use std::path::{Path, PathBuf};

use ackee_terragen::Field;
use ackee_terragen::graph::slope_degrees;
use ackee_terragen::rules::Rules;
use ackee_terragen::spline::Spline;
use ackee_terragen::stack::{StackContext, base_layer, collapse};
use ackee_terrain::stack::{Delta, StackBlend, StackLayer, StackSource, save_delta};
use ackee_terrain::{CELL_RESOLUTION, TerrainAsset, TerrainLayer, VERTEX_RESOLUTION};

const WORLD: f32 = 1024.0;
const RANGE: f32 = 200.0;
const TILES: (u32, u32) = (4, 2);
const ROCK: usize = 3;
const MOSS: u8 = 5;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_terragen_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const GRAPH: &str = r#"(
    seed: 11,
    world_size: 1024.0,
    height_range: 200.0,
    tiles: (4, 2),
    nodes: [
        (name: "hill", op: Mountain(center: (0.3, 0.25), radius: 0.12, height: 0.9)),
        (name: "ground", op: Fbm(frequency: 6.0, octaves: 4)),
        (name: "low", op: Scale(input: "ground", scale: 0.05, offset: 0.05)),
        (name: "land", op: Add(a: "hill", b: "low")),
    ],
    outputs: (height: "land"),
)"#;

const ROAD: &str = r#"(
    points: [(40.0, 40.0, 256.0), (140.0, 60.0, 256.0), (240.0, 85.0, 256.0), (340.0, 90.0, 256.0), (440.0, 60.0, 256.0), (540.0, 30.0, 256.0), (640.0, 20.0, 256.0), (740.0, 20.0, 256.0), (840.0, 20.0, 256.0), (940.0, 20.0, 256.0)],
    width: 8.0,
    falloff: 6.0,
    mode: Flatten,
    paint: Some((2, 1.0)),
)"#;

const RULES: &str = "(rules: [(layer: 3, slope: Some((45.0, 90.0)))])";

/// A terrain whose stack is a generator, a road, cliff rules and a hand-painted patch of moss.
fn terrain(dir: &Path) -> (PathBuf, TerrainAsset) {
    std::fs::write(dir.join("land.terraingen.ron"), GRAPH).unwrap();
    std::fs::write(dir.join("road.spline.ron"), ROAD).unwrap();
    std::fs::write(dir.join("cliffs.rules.ron"), RULES).unwrap();
    let manifest = dir.join("valley.terrain.ron");
    let layers = ["grass", "dirt", "road", "rock", "sand", "moss"]
        .map(TerrainLayer::new)
        .to_vec();
    let mut asset = TerrainAsset::new(TILES, layers);
    let mut moss = Delta::default();
    for row in 10..40 {
        for column in 10..40 {
            moss.splat_mut(MOSS)[Delta::index(column, row)] = 1.0;
        }
    }
    let mut paint = StackLayer::paint("Moss", StackBlend::Alpha);
    paint.set_painted((0, 0), Some(save_delta(&manifest, &moss).unwrap()));
    let source = |s: StackSource| StackLayer {
        name: "layer".into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source: s,
    };
    asset.manifest.stack = vec![
        source(StackSource::Generator {
            graph: "land.terraingen.ron".into(),
        }),
        source(StackSource::Spline {
            spline: "road.spline.ron".into(),
        }),
        source(StackSource::Rules {
            rules: "cliffs.rules.ron".into(),
        }),
        paint,
    ];
    (manifest, asset)
}

fn context(manifest: &Path, asset: &TerrainAsset) -> StackContext {
    StackContext::load(manifest, &asset.manifest.stack, TILES, WORLD, RANGE).unwrap()
}

fn tiles(asset: &TerrainAsset) -> Vec<Vec<u8>> {
    asset
        .manifest
        .tile_coords()
        .map(|(x, z)| asset.tile(x, z).encode())
        .collect()
}

/// A tile's heights as a field, normalized.
fn heights(asset: &TerrainAsset, x: u32, z: u32) -> Field {
    let tile = asset.tile(x, z);
    Field::from_fn(
        (0, 0),
        VERTEX_RESOLUTION as usize,
        VERTEX_RESOLUTION as usize,
        |c, r| f32::from(tile.height(c as u32, r as u32)) / 65535.0,
    )
}

#[test]
fn a_stack_evaluates_the_same_twice_and_comes_back_after_hiding_a_layer() {
    let dir = scratch("twice");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let first = tiles(&asset);
    ctx.rebuild(&mut asset, None).unwrap();
    assert_eq!(tiles(&asset), first, "evaluating twice changed the tiles");

    asset.manifest.stack[1].visible = false;
    let changed = ctx.rebuild(&mut asset, None).unwrap();
    assert!(!changed.is_empty(), "hiding the road changed nothing");
    asset.manifest.stack[1].visible = true;
    ctx.rebuild(&mut asset, None).unwrap();
    assert_eq!(
        tiles(&asset),
        first,
        "showing the road again did not restore the tiles"
    );
    asset.check_seams().unwrap();

    // The hand-painted moss is on top.
    assert_eq!(asset.tile(0, 0).splat(20, 20)[MOSS as usize], 255);
}

#[test]
fn cliffs_get_rock_and_nothing_else() {
    let dir = scratch("cliffs");
    let (manifest, mut asset) = terrain(&dir);
    context(&manifest, &asset)
        .rebuild(&mut asset, None)
        .unwrap();
    let spacing = WORLD / (TILES.0 * CELL_RESOLUTION) as f32;
    let mut cliffs = 0;
    for (x, z) in asset.manifest.tile_coords() {
        let slope = slope_degrees(&heights(&asset, x, z), spacing, RANGE);
        let tile = asset.tile(x, z);
        // Inside the tile (its edge slopes are one-sided) and clear of the moss.
        for row in 1..CELL_RESOLUTION {
            for column in 1..CELL_RESOLUTION {
                if (x, z) == (0, 0) && column < 40 && row < 40 {
                    continue;
                }
                if slope.get(column as usize, row as usize) > 45.5 {
                    cliffs += 1;
                    let mut rock = [0u8; 8];
                    rock[ROCK] = 255;
                    assert_eq!(
                        tile.splat(column, row),
                        rock,
                        "tile ({x}, {z}) at ({column}, {row})"
                    );
                }
            }
        }
    }
    assert!(cliffs > 100, "the hill has only {cliffs} cliff samples");
}

#[test]
fn changing_a_rule_repaints_only_its_layer() {
    let dir = scratch("rules");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let before = asset.clone();
    ctx.set_rules(
        "cliffs.rules.ron",
        Rules::parse("(rules: [(layer: 3, slope: Some((30.0, 90.0)), blend: 5.0)])").unwrap(),
    );
    let changed = ctx.rebuild(&mut asset, None).unwrap();
    assert!(!changed.is_empty());
    for (x, z) in asset.manifest.tile_coords() {
        let (old, new) = (before.tile(x, z), asset.tile(x, z));
        assert_eq!(old.heights(), new.heights(), "a rule moved the ground");
        // The moss painted above the rules is untouched.
        for row in 10..40 {
            for column in 10..40 {
                if (x, z) == (0, 0) {
                    assert_eq!(old.splat(column, row), new.splat(column, row));
                }
            }
        }
    }
}

#[test]
fn a_road_over_a_hill_keeps_a_level_cross_section() {
    let dir = scratch("road");
    let (manifest, mut asset) = terrain(&dir);
    context(&manifest, &asset)
        .rebuild(&mut asset, None)
        .unwrap();
    // The road runs along z = 256 m: tile row 1, row 0 of it (and tile row 0's last row).
    let height_at = |gx: u32, gz: u32| {
        let (tx, column) = (
            (gx / CELL_RESOLUTION).min(TILES.0 - 1),
            gx - (gx / CELL_RESOLUTION).min(TILES.0 - 1) * CELL_RESOLUTION,
        );
        let (tz, row) = (
            (gz / CELL_RESOLUTION).min(TILES.1 - 1),
            gz - (gz / CELL_RESOLUTION).min(TILES.1 - 1) * CELL_RESOLUTION,
        );
        f32::from(asset.tile(tx, tz).height(column, row)) / 65535.0 * RANGE
    };
    let mut worst: f32 = 0.0;
    for gx in (60..880).step_by(10) {
        let (left, right) = (height_at(gx, 253), height_at(gx, 259));
        let cross = ((right - left) / 6.0).atan().to_degrees().abs();
        worst = worst.max(cross);
    }
    assert!(worst < 1.0, "the road leans {worst}° across");
    // It is painted with the road layer.
    assert_eq!(asset.tile(1, 1).splat(44, 0)[2], 255);
}

#[test]
fn moving_a_control_point_rebuilds_only_the_tiles_it_touches() {
    let dir = scratch("move");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let mut road = ctx.spline("road.spline.ron").unwrap().clone();
    let before_bounds = road.bounds(Some(9));
    road.points[9][2] = 300.0;
    let after_bounds = road.bounds(Some(9));
    let tile_size = WORLD / TILES.0 as f32;
    let mut touched = Spline::tiles_in(before_bounds, tile_size, TILES);
    touched.extend(Spline::tiles_in(after_bounds, tile_size, TILES));
    touched.sort();
    touched.dedup();
    ctx.set_spline("road.spline.ron", road);

    let mut partial = asset.clone();
    ctx.rebuild(&mut partial, Some(&touched)).unwrap();
    let changed = ctx.rebuild(&mut asset, None).unwrap();
    assert!(!changed.is_empty());
    for tile in &changed {
        assert!(
            touched.contains(tile),
            "{tile:?} changed but is not among {touched:?}"
        );
    }
    assert!(touched.len() <= 4, "{touched:?}");
    for (x, z) in asset.manifest.tile_coords() {
        let (a, b) = (partial.tile(x, z), asset.tile(x, z));
        assert!(
            a.heights() == b.heights(),
            "heights of ({x}, {z}) differ; touched {touched:?}"
        );
        assert!(a == b, "({x}, {z}) differs; touched {touched:?}");
    }
    assert_eq!(
        tiles(&partial),
        tiles(&asset),
        "rebuilding the touched tiles is not the whole rebuild"
    );
}

#[test]
fn a_plain_terrain_becomes_one_base_layer_and_collapsing_keeps_the_tiles() {
    let dir = scratch("collapse");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let evaluated = asset.clone();
    collapse(&manifest, &mut asset).unwrap();
    assert_eq!(asset.manifest.stack.len(), 1);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    for (x, z) in asset.manifest.tile_coords() {
        assert_eq!(asset.tile(x, z).heights(), evaluated.tile(x, z).heights());
        // Exactly: the paint byte for byte too.
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                assert_eq!(
                    asset.tile(x, z).splat(column, row),
                    evaluated.tile(x, z).splat(column, row),
                    "({x}, {z}) ({column}, {row})"
                );
            }
        }
    }
    // And the manifest round-trips with its stack.
    let text = asset.manifest.to_ron();
    let back = ackee_terrain::TerrainManifest::parse(&text, &manifest).unwrap();
    assert_eq!(back.stack, asset.manifest.stack);
    let _ = base_layer;
}

#[test]
fn a_lakes_carve_meets_its_water_all_round_its_shore() {
    let dir = scratch("lake");
    let manifest = dir.join("vale.terrain.ron");
    std::fs::write(
        dir.join("tarn.water.ron"),
        "(shape: Lake(shore: [(-80.0, -60.0), (90.0, -70.0), (100.0, 60.0), (-70.0, 80.0)]), level: 30.0, depth: 8.0, shore: 12.0)",
    )
    .unwrap();
    std::fs::write(dir.join("land.terraingen.ron"), GRAPH).unwrap();
    let mut asset = TerrainAsset::new(TILES, vec![TerrainLayer::new("grass")]);
    let layer = |s: StackSource| StackLayer {
        name: "layer".into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source: s,
    };
    // The lake sits in the hollow east of the hill, its origin 700 m along and 250 m in.
    let offset = [700.0, 0.0, 250.0];
    asset.manifest.stack = vec![
        layer(StackSource::Generator {
            graph: "land.terraingen.ron".into(),
        }),
        layer(StackSource::Water {
            body: "tarn.water.ron".into(),
            offset,
        }),
    ];
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let spacing = WORLD / (TILES.0 * CELL_RESOLUTION) as f32;
    let ground = |x: f32, z: f32| {
        let (gx, gz) = ((x / spacing).round() as u32, (z / spacing).round() as u32);
        let tx = (gx / CELL_RESOLUTION).min(TILES.0 - 1);
        let tz = (gz / CELL_RESOLUTION).min(TILES.1 - 1);
        f32::from(
            asset
                .tile(tx, tz)
                .height(gx - tx * CELL_RESOLUTION, gz - tz * CELL_RESOLUTION),
        ) / 65535.0
            * RANGE
    };
    let shore = [
        (-80.0f32, -60.0f32),
        (90.0, -70.0),
        (100.0, 60.0),
        (-70.0, 80.0),
    ];
    let mut worst: f32 = 0.0;
    for i in 0..4 {
        let (a, b) = (shore[i], shore[(i + 1) % 4]);
        for k in 0..20 {
            let t = k as f32 / 20.0;
            let (x, z) = (
                a.0 + (b.0 - a.0) * t + offset[0],
                a.1 + (b.1 - a.1) * t + offset[2],
            );
            worst = worst.max((ground(x, z) - 30.0).abs());
        }
    }
    // Within a sample's spacing of slope: the bank rises half a metre a metre.
    assert!(worst < 0.6, "the shore misses the water by {worst} m");
    assert!(
        (ground(offset[0] + 10.0, offset[2] + 10.0) - 22.0).abs() < 0.1,
        "the bed in the middle"
    );
}

/// The stack's tiles are the whole terrain's evaluation cut into tiles: the rules' slopes at a
/// tile's edge read the neighbour's samples, the road and the generator are the same either
/// side, so there is nothing to stitch.
#[test]
fn a_stack_has_no_seams() {
    use ackee_terragen::Rect;
    let dir = scratch("seams");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    asset.check_seams().unwrap();
    let whole = ctx
        .evaluate_region(&asset.manifest.stack, Rect::terrain(TILES))
        .unwrap();
    let width = whole.height.width;
    let mut rock_on_edges = 0;
    for (x, z) in asset.manifest.tile_coords() {
        let tile = asset.tile(x, z);
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let (gx, gz) = (x * CELL_RESOLUTION + column, z * CELL_RESOLUTION + row);
                let i = gz as usize * width + gx as usize;
                assert_eq!(
                    tile.height(column, row),
                    ackee_terragen::quantize(whole.height.data[i]),
                    "({x}, {z}) ({column}, {row})"
                );
                let splat = ackee_terragen::stack::quantize_weights(&whole.splat[i]);
                assert_eq!(
                    tile.splat(column, row),
                    splat,
                    "({x}, {z}) ({column}, {row})"
                );
                if (column == 0 || column == CELL_RESOLUTION) && splat[ROCK] > 0 {
                    rock_on_edges += 1;
                }
            }
        }
    }
    // The hill's cliffs cross tile edges, so the rules really were tested there.
    assert!(rock_on_edges > 0);
}

/// A stroke recorded into a paint layer comes back exactly when the stack is rebuilt: the
/// sculpted heights through a half-opaque Add layer under the rules, and the paint through
/// the moss layer on top.
#[test]
fn a_stroke_replays_exactly() {
    let dir = scratch("stroke");
    let (manifest, mut asset) = terrain(&dir);
    // A sculpt layer between the generator and the road, half opaque.
    let mut sculpt = StackLayer::paint("Sculpt", StackBlend::Add);
    sculpt.opacity = 0.6;
    asset.manifest.stack.insert(1, sculpt);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();

    // Raise a bump in tile (2, 0) and paint sand (layer 4) across part of it.
    let tile = (2, 0);
    let before = asset.tile(tile.0, tile.1).clone();
    let mut after = before.clone();
    for row in 30..90 {
        for column in 40..120 {
            let lift = ((column - 40) * (row - 30)) as u16 % 900;
            after.set_height(
                column,
                row,
                before.height(column, row).saturating_add(lift + 17),
            );
            if column > 70 {
                let mut w = [0u8; 8];
                w[4] = 200;
                w[0] = 55;
                after.set_splat(column, row, w);
            }
        }
    }
    let mut stack = asset.manifest.stack.clone();
    // The heights into the sculpt layer, the paint into the moss layer on top.
    let mut heights_only = after.clone();
    for row in 0..VERTEX_RESOLUTION {
        for column in 0..VERTEX_RESOLUTION {
            heights_only.set_splat(column, row, before.splat(column, row));
        }
    }
    ctx.record_stroke(&mut stack, 1, tile, &before, &heights_only)
        .unwrap();
    let top = stack.len() - 1;
    ctx.record_stroke(&mut stack, top, tile, &heights_only, &after)
        .unwrap();
    assert!(stack[1].painted(tile).is_some() && stack[top].painted(tile).is_some());
    asset.manifest.stack = stack;
    ctx.rebuild(&mut asset, None).unwrap();
    let rebuilt = asset.tile(tile.0, tile.1);
    assert_eq!(rebuilt.heights(), after.heights(), "the heights drifted");
    // Where the paint stroke went. (Elsewhere the rules above the sculpt layer repaint by the
    // new slopes, which is the stack doing its job.)
    for row in 0..VERTEX_RESOLUTION {
        for column in 0..VERTEX_RESOLUTION {
            if after.splat(column, row) == before.splat(column, row) {
                continue;
            }
            assert_eq!(
                rebuilt.splat(column, row),
                after.splat(column, row),
                "the paint at ({column}, {row})"
            );
        }
    }
}

/// What a change of the stack can reach is what gets rebuilt, and rebuilding just that gives
/// the tiles a full rebuild does.
#[test]
fn a_change_rebuilds_only_the_tiles_it_reaches() {
    use std::collections::BTreeSet;
    let dir = scratch("reach");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    let check = |ctx: &mut ackee_terragen::stack::StackContext,
                 asset: &TerrainAsset,
                 touched: &BTreeSet<(u32, u32)>| {
        let list: Vec<(u32, u32)> = touched.iter().copied().collect();
        let mut partial = asset.clone();
        ctx.rebuild(&mut partial, Some(&list)).unwrap();
        let mut full = asset.clone();
        let changed = ctx.rebuild(&mut full, None).unwrap();
        assert!(!changed.is_empty(), "the change changed nothing");
        for tile in &changed {
            assert!(
                touched.contains(tile),
                "{tile:?} changed, not in {touched:?}"
            );
        }
        assert_eq!(tiles(&partial), tiles(&full));
        full
    };

    // Hiding the moss: its one tile and, because rules read beside a sample, the ring round it.
    let old = asset.manifest.stack.clone();
    let mut new = old.clone();
    new[3].visible = false;
    let touched = ctx.changed_tiles(&old, &new).unwrap();
    assert_eq!(
        touched,
        [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().collect()
    );
    asset.manifest.stack = new;
    asset = check(&mut ctx, &asset, &touched);

    // Moving the road's last control point on disk: the tiles its old and new curve cross
    // near the end, and the ring round them.
    let mut moved = ctx.spline("road.spline.ron").unwrap().clone();
    moved.points[9][2] = 300.0;
    std::fs::write(dir.join("road.spline.ron"), moved.to_ron()).unwrap();
    let stack = asset.manifest.stack.clone();
    let touched = ctx.refresh(&stack).unwrap().unwrap();
    assert!(!touched.is_empty(), "{touched:?}");
    let ring: BTreeSet<(u32, u32)> = touched
        .iter()
        .flat_map(|&(x, z)| {
            (z.saturating_sub(1)..=(z + 1).min(TILES.1 - 1)).flat_map(move |z| {
                (x.saturating_sub(1)..=(x + 1).min(TILES.0 - 1)).map(move |x| (x, z))
            })
        })
        .collect();
    assert!(ring.len() < 8, "the whole road was rebuilt: {ring:?}");
    asset = check(&mut ctx, &asset, &ring);

    // Changing a rule reaches everything.
    let mut rules = asset.manifest.stack.clone();
    rules[2].opacity = 0.5;
    assert!(ctx.changed_tiles(&asset.manifest.stack, &rules).is_none());
}

/// The cook refuses tiles a changed stack no longer gives, and says how to fix it.
#[test]
fn a_stale_manifest_names_the_command_that_rebuilds_it() {
    use ackee_terragen::build::{Hashes, build_tiles};
    let dir = scratch("stale");
    let (manifest, mut asset) = terrain(&dir);
    let mut ctx = context(&manifest, &asset);
    ctx.rebuild(&mut asset, None).unwrap();
    asset.save(&manifest).unwrap();
    // Rebuilt from its files: the same hashes.
    let built = build_tiles(&manifest, WORLD, RANGE, Hashes::Update).unwrap();
    assert!(built.built);
    // The road moves; its tiles no longer hash as recorded.
    let mut road = ctx.spline("road.spline.ron").unwrap().clone();
    road.points[3][2] = 200.0;
    std::fs::write(dir.join("road.spline.ron"), road.to_ron()).unwrap();
    for (x, z) in asset.manifest.tile_coords() {
        let _ = std::fs::remove_file(ackee_terrain::tile_path(&manifest, x, z));
    }
    let error = build_tiles(&manifest, WORLD, RANGE, Hashes::Check).unwrap_err();
    assert!(error.contains("ackee terrain build"), "{error}");
    assert!(!error.contains("terrain generate"), "{error}");
}
