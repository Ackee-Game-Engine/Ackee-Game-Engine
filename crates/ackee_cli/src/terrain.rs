//! `ackee terrain` (Phase 51h): generating, building, importing, exporting and scattering
//! terrains from the command line.

use std::path::{Path, PathBuf};

use ackee_engine::terragen::build::{Hashes, build_tiles, dimensions_from_stack};
use ackee_engine::terragen::graph::Graph;
use ackee_engine::terragen::heightmap::{Heightmap, Region, export_splat};
use ackee_engine::terragen::scatter::Scatter;
use ackee_engine::terragen::spline::Frame;
use ackee_engine::terragen::{generate, stamp_images};
use ackee_engine::terrain::{TerrainAsset, TerrainLayer, TerrainManifest};

pub const USAGE: &str = "\
    ackee terrain generate <graph.terraingen.ron> --out <name.terrain.ron> [--seed N]
        Evaluate a generator graph into a terrain (its tiles, and its biome map if the graph
        has a biome output). An existing terrain at --out keeps its layers and foliage.
    ackee terrain build <name.terrain.ron> [--world-size M --height M]
        Rebuild a terrain's tiles from its layer stack and record their hashes.
    ackee terrain import <name.terrain.ron> <heightmap> [--region x,z,w,d] [--size w,h]
                         [--range lo,hi]
        Resample a heightmap (PNG, TIFF, EXR or RAW) onto the terrain, or onto a region of its
        grid in height samples.
    ackee terrain export <name.terrain.ron> --height <out> [--splat <out.png>]
        Write the heights (.png, .r16, .r32, .exr) and the splat weights (two RGBA PNGs,
        `<out>` and `<out>` with `_1` before the extension).
    ackee terrain scatter <name.terrain.ron> <rules.scatter.ron> [--world-size M --height M]
                          [--props out.json]
        Scatter trees into the terrain's tiles; props are listed (or written to --props).";

fn value<'a>(options: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.as_deref())
}

fn numbers<const N: usize>(text: &str, what: &str) -> Result<[f32; N], String> {
    let parts: Vec<f32> = text
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{what} takes {N} numbers separated by commas, not `{text}`"))?;
    parts
        .try_into()
        .map_err(|_| format!("{what} takes {N} numbers separated by commas, not `{text}`"))
}

/// The terrain's size and height range: given, or its stack's generator graph's.
fn dimensions(
    manifest_path: &Path,
    options: &[(String, Option<String>)],
) -> Result<(f32, f32), String> {
    let manifest = TerrainManifest::load(manifest_path).map_err(|e| e.to_string())?;
    let given = |name: &str| -> Result<Option<f32>, String> {
        value(options, name)
            .map(|v| {
                v.parse::<f32>()
                    .map_err(|_| format!("{name} takes a number of metres"))
            })
            .transpose()
    };
    match (given("--world-size")?, given("--height")?) {
        (Some(size), Some(height)) => Ok((size, height)),
        (None, None) => dimensions_from_stack(manifest_path, &manifest).ok_or_else(|| {
            "the terrain has no generator graph to give its size: pass --world-size and --height"
                .to_owned()
        }),
        _ => Err("pass both --world-size and --height".into()),
    }
}

pub fn cmd_terrain(
    action: &str,
    positional: &[String],
    options: &[(String, Option<String>)],
) -> Result<(), String> {
    let path = |i: usize, what: &str| -> Result<PathBuf, String> {
        positional
            .get(i)
            .map(PathBuf::from)
            .ok_or_else(|| format!("ackee terrain {action} needs {what}\n\n{USAGE}"))
    };
    match action {
        "generate" => {
            let graph_path = path(0, "a generator graph")?;
            let out = value(options, "--out")
                .map(PathBuf::from)
                .ok_or_else(|| format!("ackee terrain generate needs --out\n\n{USAGE}"))?;
            let text = std::fs::read_to_string(&graph_path)
                .map_err(|e| format!("cannot read `{}`: {e}", graph_path.display()))?;
            let mut graph =
                Graph::parse(&text).map_err(|e| format!("`{}`: {e}", graph_path.display()))?;
            if let Some(seed) = value(options, "--seed") {
                graph.seed = seed
                    .parse()
                    .map_err(|_| "--seed takes a whole number".to_owned())?;
            }
            let images = stamp_images(&graph, graph_path.parent().unwrap_or(Path::new(".")))?;
            let existing = TerrainManifest::load(&out)
                .ok()
                .filter(|m| m.tiles == graph.tiles);
            let layers = existing.as_ref().map_or_else(
                || {
                    let count = graph
                        .outputs
                        .splat
                        .iter()
                        .map(|s| s.layer + 1)
                        .max()
                        .unwrap_or(1);
                    (0..count)
                        .map(|i| TerrainLayer::new(format!("layer{i}")))
                        .collect()
                },
                |m| m.layers.clone(),
            );
            let started = std::time::Instant::now();
            let mut generated = generate(&graph, &images, layers)?;
            if let Some(existing) = existing {
                let hashes = generated.asset.manifest.hashes.clone();
                generated.asset.manifest = TerrainManifest { hashes, ..existing };
            }
            if let Some(dir) = out.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
            }
            let report = generated.asset.save(&out).map_err(|e| e.to_string())?;
            if let Some(biome) = &generated.biome {
                let path = ackee_engine::terrain::biome_path(&out);
                biome
                    .save(&path)
                    .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
            }
            println!(
                "generated {} × {} tiles (seed {}) in {:.1} s; wrote {} tiles to `{}`",
                graph.tiles.0,
                graph.tiles.1,
                graph.seed,
                started.elapsed().as_secs_f32(),
                report.written.len(),
                out.display()
            );
            Ok(())
        }
        "build" => {
            let manifest = path(0, "a terrain")?;
            let (size, height) = dimensions(&manifest, options)?;
            let built = build_tiles(&manifest, size, height, Hashes::Update)?;
            if built.built {
                println!(
                    "built {} tiles of `{}` from its stack",
                    built.tiles,
                    manifest.display()
                );
            } else {
                println!(
                    "`{}` has no layer stack; its tiles are what it is",
                    manifest.display()
                );
            }
            Ok(())
        }
        "import" => {
            let manifest = path(0, "a terrain")?;
            let image = path(1, "a heightmap")?;
            let size = value(options, "--size")
                .map(|s| numbers::<2>(s, "--size").map(|[w, h]| (w as u32, h as u32)))
                .transpose()?;
            let range = value(options, "--range")
                .map(|s| numbers::<2>(s, "--range").map(|[lo, hi]| (lo, hi)))
                .transpose()?;
            let region = value(options, "--region")
                .map(|s| {
                    numbers::<4>(s, "--region").map(|[x, z, width, depth]| Region {
                        x: x as u32,
                        z: z as u32,
                        width: width as u32,
                        depth: depth as u32,
                    })
                })
                .transpose()?;
            let map = Heightmap::read(&image, size, range)?;
            let mut asset = TerrainAsset::load(&manifest).map_err(|e| e.to_string())?;
            let changed = map.import(&mut asset, region);
            asset.save(&manifest).map_err(|e| e.to_string())?;
            println!(
                "imported a {} × {} heightmap; {} tiles changed",
                map.width,
                map.height,
                changed.len()
            );
            Ok(())
        }
        "export" => {
            let manifest = path(0, "a terrain")?;
            let asset = TerrainAsset::load(&manifest).map_err(|e| e.to_string())?;
            let mut wrote = false;
            if let Some(out) = value(options, "--height") {
                Heightmap::from_terrain(&asset).write(Path::new(out))?;
                println!("wrote the heights to `{out}`");
                wrote = true;
            }
            if let Some(out) = value(options, "--splat") {
                let first = PathBuf::from(out);
                export_splat(&asset, 0, &first)?;
                let stem = first
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let second = first.with_file_name(format!("{stem}_1.png"));
                export_splat(&asset, 1, &second)?;
                println!(
                    "wrote the splat weights to `{}` and `{}`",
                    first.display(),
                    second.display()
                );
                wrote = true;
            }
            if wrote {
                Ok(())
            } else {
                Err(format!(
                    "ackee terrain export needs --height or --splat\n\n{USAGE}"
                ))
            }
        }
        "scatter" => {
            let manifest = path(0, "a terrain")?;
            let rules = path(1, "a scatter file")?;
            let (size, height) = dimensions(&manifest, options)?;
            let scatter = Scatter::parse(
                &std::fs::read_to_string(&rules)
                    .map_err(|e| format!("cannot read `{}`: {e}", rules.display()))?,
            )
            .map_err(|e| format!("`{}`: {e}", rules.display()))?;
            let mut asset = TerrainAsset::load(&manifest).map_err(|e| e.to_string())?;
            let biome = ackee_engine::terrain::BiomeMap::load(&ackee_engine::terrain::biome_path(
                &manifest,
            ))
            .ok();
            let frame = Frame {
                spacing: size
                    / (asset.manifest.tiles.0 * ackee_engine::terrain::CELL_RESOLUTION) as f32,
                height_range: height,
            };
            let placed = ackee_engine::terragen::apply::apply_scatter(
                &scatter,
                &mut asset,
                frame,
                biome.as_ref(),
                &[],
                None,
            )?;
            asset.save(&manifest).map_err(|e| e.to_string())?;
            println!(
                "scattered {} trees and {} props; {} layers grow at runtime",
                placed.trees,
                placed.props.len(),
                placed.runtime
            );
            if let Some(out) = value(options, "--props") {
                let list: Vec<serde_json::Value> = placed
                    .props
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "prefab": p.prefab,
                            "position": p.position,
                            "yaw": p.yaw,
                            "tilt": [p.tilt.0, p.tilt.1],
                            "scale": p.scale,
                        })
                    })
                    .collect();
                std::fs::write(out, serde_json::to_string_pretty(&list).expect("json"))
                    .map_err(|e| format!("cannot write `{out}`: {e}"))?;
            }
            Ok(())
        }
        other => Err(format!("unknown terrain action `{other}`\n\n{USAGE}")),
    }
}
