//! `ackee terrain` (Phase 51h): generating, building, importing, exporting and scattering
//! terrains from the command line.

use std::path::{Path, PathBuf};

use ackee_engine::terragen::Rect;
use ackee_engine::terragen::build::{Hashes, build_tiles, dimensions_from_stack};
use ackee_engine::terragen::gpu::preview;
use ackee_engine::terragen::graph::Graph;
use ackee_engine::terragen::heightmap::{Heightmap, Region, export_field, export_splat};
use ackee_engine::terragen::scatter::{
    ObstacleDesc, Scatter, TagArea, areas_from_scene, obstacles_from_scene,
};
use ackee_engine::terragen::spline::{Frame, RiverSettings, graph_rivers};
use ackee_engine::terragen::{generate, stamp_images};
use ackee_engine::terrain::{TerrainAsset, TerrainLayer, TerrainManifest};
use ackee_gpu_jobs::ToolDevice;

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
        Write the heights (.png, .r16, .r32, .exr, .tif) and the splat weights (two RGBA PNGs,
        `<out>` and `<out>` with `_1` before the extension).
    ackee terrain scatter <name.terrain.ron> <rules.scatter.ron> [--world-size M --height M]
                          [--props out.json] [--obstacles <scene.ron>]
        Scatter trees into the terrain's tiles; props are listed (or written to --props).
        With --obstacles, the scene's colliders are kept clear of too, and its tagged
        trigger volumes are areas the layers' `tags` filter by.
    ackee terrain obstacles <scene.ron> <rules.scatter.ron> --terrain <name.terrain.ron>
        Write the scene's colliders on the terrain into the scatter file's `obstacles`, and
        its tagged trigger volumes into its `areas`, so every rebuild of the stack (the
        editor's, the cook's) keeps clear of them and filters by them.
    ackee terrain rivers <graph.terraingen.ron> --out <dir> [--threshold F] [--width M]
                         [--depth M] [--min-length M] [--water]
        Trace the graph's river network (the water its flow nodes route over the whole
        terrain) into `river_N.spline.ron` files carving their channels, and with --water a
        `river_N.water.ron` body along each for Phase 52's water.
    ackee terrain preview <graph.terraingen.ron> --out <out.png> [--node name]
                          [--region x,z,w,d] [--gpu | --cpu]
        Evaluate one node (the height output by default) over a region (the whole terrain by
        default) and write it as a 16-bit PNG: on the GPU, held to the CPU, with --gpu.";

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

fn read_graph(path: &Path) -> Result<Graph, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    Graph::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))
}

/// A scene's colliders on a terrain (its manifest's path, which the scene names relative to
/// the scene's asset directory), as obstacles in the terrain's own metres, and its tagged
/// trigger volumes as areas (Phase 54a).
fn scene_obstacles(
    scene: &Path,
    manifest: &Path,
) -> Result<(Vec<ObstacleDesc>, Vec<TagArea>), String> {
    let file = ackee_engine::scene::format::SceneFile::load(scene)
        .map_err(|e| format!("`{}`: {e}", scene.display()))?;
    let terrain = TerrainManifest::load(manifest).map_err(|e| e.to_string())?;
    // The scene names the manifest relative to its own directory.
    let root = scene.parent().unwrap_or(Path::new("."));
    let name = manifest
        .strip_prefix(root)
        .unwrap_or(manifest)
        .to_string_lossy()
        .replace('\\', "/");
    let mut found = None;
    for entity in &file.entities {
        entity.visit(&mut |e| {
            if let Some(desc) = &e.terrain
                && desc.asset == name
            {
                found = Some(desc.world_size);
            }
        });
    }
    let world_size =
        found.ok_or_else(|| format!("`{}` places no terrain `{name}`", scene.display()))?;
    let depth = world_size * terrain.tiles.1 as f32 / terrain.tiles.0 as f32;
    Ok((
        obstacles_from_scene(&file.entities, &name, depth),
        areas_from_scene(&file.entities, &name, depth),
    ))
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
            let mut scatter = Scatter::load(&rules)?;
            let obstacles: Vec<(f32, f32, f32)> = match value(options, "--obstacles") {
                Some(scene) => {
                    let (found, areas) = scene_obstacles(Path::new(scene), &manifest)?;
                    scatter.areas.extend(areas);
                    found
                        .into_iter()
                        .map(|o| (o.at[0], o.at[1], o.radius))
                        .collect()
                }
                None => Vec::new(),
            };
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
                &obstacles,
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
        "obstacles" => {
            let scene = path(0, "a scene")?;
            let rules = path(1, "a scatter file")?;
            let manifest = value(options, "--terrain")
                .map(PathBuf::from)
                .ok_or_else(|| format!("ackee terrain obstacles needs --terrain\n\n{USAGE}"))?;
            let (found, areas) = scene_obstacles(&scene, &manifest)?;
            let text = std::fs::read_to_string(&rules)
                .map_err(|e| format!("cannot read `{}`: {e}", rules.display()))?;
            let mut scatter =
                Scatter::parse(&text).map_err(|e| format!("`{}`: {e}", rules.display()))?;
            scatter.obstacles = found;
            scatter.areas = areas;
            std::fs::write(&rules, scatter.to_ron())
                .map_err(|e| format!("cannot write `{}`: {e}", rules.display()))?;
            println!(
                "wrote {} obstacles and {} tagged areas into `{}`",
                scatter.obstacles.len(),
                scatter.areas.len(),
                rules.display()
            );
            Ok(())
        }
        "rivers" => {
            let graph_path = path(0, "a generator graph")?;
            let out = value(options, "--out")
                .map(PathBuf::from)
                .ok_or_else(|| format!("ackee terrain rivers needs --out\n\n{USAGE}"))?;
            let graph = read_graph(&graph_path)?;
            let images = stamp_images(&graph, graph_path.parent().unwrap_or(Path::new(".")))?;
            let prepared = graph.prepare(&images)?;
            let number = |name: &str, default: f32| -> Result<f32, String> {
                value(options, name).map_or(Ok(default), |v| {
                    v.parse::<f32>()
                        .map_err(|_| format!("{name} takes a number"))
                })
            };
            let defaults = RiverSettings::default();
            let settings = RiverSettings {
                threshold: number("--threshold", defaults.threshold)?,
                width: number("--width", defaults.width)?,
                depth: number("--depth", defaults.depth)?,
                min_length: number("--min-length", defaults.min_length)?,
            };
            let input = graph
                .nodes
                .iter()
                .find_map(|node| match &node.op {
                    ackee_engine::terragen::graph::Op::FlowAccumulation { input }
                    | ackee_engine::terragen::graph::Op::RiverCarve { input, .. } => {
                        Some(input.clone())
                    }
                    _ => None,
                })
                .ok_or("the graph has no FlowAccumulation or RiverCarve node to route water")?;
            let rivers = graph_rivers(&prepared, &input, settings)?;
            std::fs::create_dir_all(&out)
                .map_err(|e| format!("cannot create `{}`: {e}", out.display()))?;
            let water = options.iter().any(|(name, _)| name == "--water");
            for (i, river) in rivers.iter().enumerate() {
                let spline = out.join(format!("river_{i}.spline.ron"));
                std::fs::write(&spline, river.to_ron())
                    .map_err(|e| format!("cannot write `{}`: {e}", spline.display()))?;
                if water {
                    let body = out.join(format!("river_{i}.water.ron"));
                    std::fs::write(&body, river.water(settings.depth * 0.4, 1.0).to_ron())
                        .map_err(|e| format!("cannot write `{}`: {e}", body.display()))?;
                }
            }
            println!("traced {} rivers into `{}`", rivers.len(), out.display());
            Ok(())
        }
        "preview" => {
            let graph_path = path(0, "a generator graph")?;
            let out = value(options, "--out")
                .map(PathBuf::from)
                .ok_or_else(|| format!("ackee terrain preview needs --out\n\n{USAGE}"))?;
            let graph = read_graph(&graph_path)?;
            let images = stamp_images(&graph, graph_path.parent().unwrap_or(Path::new(".")))?;
            let prepared = graph.prepare(&images)?;
            let node = value(options, "--node")
                .unwrap_or(&graph.outputs.height)
                .to_owned();
            let rect = match value(options, "--region") {
                Some(text) => {
                    let [x, z, w, d] = numbers::<4>(text, "--region")?;
                    Rect::new(x as i64, z as i64, w as usize, d as usize)
                }
                None => graph.terrain_rect(),
            };
            let device = if options.iter().any(|(n, _)| n == "--gpu") {
                ToolDevice::Gpu
            } else if options.iter().any(|(n, _)| n == "--cpu") {
                ToolDevice::Cpu
            } else {
                ToolDevice::Auto
            };
            let started = std::time::Instant::now();
            let (fields, ran) =
                preview(&prepared, rect, &[&node], device, device == ToolDevice::Gpu)?;
            export_field(&fields[&node], &out)?;
            println!(
                "previewed `{node}` over {} × {} samples on the {} in {:.2} s: `{}`",
                rect.width,
                rect.height,
                if ran.on_gpu() { "GPU" } else { "CPU" },
                started.elapsed().as_secs_f32(),
                out.display()
            );
            Ok(())
        }
        other => Err(format!("unknown terrain action `{other}`\n\n{USAGE}")),
    }
}
