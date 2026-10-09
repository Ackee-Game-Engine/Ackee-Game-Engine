//! The frame debugger (Phase 47c): for parity samples' scenes on both tiers, the pass list the
//! debugger shows is the render graph's -- every pass once, in an order where each reads only
//! what an earlier pass wrote or the frame imported -- and inspecting a texture after a pass
//! leaves the frame exactly as it was.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ackee_engine::game::load_scene_file;
use ackee_engine::prelude::*;
use ackee_engine::render::graph::PassInspect;
use ackee_engine::render::{RenderError, Tier};

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(160, 90)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// The scene with its renderer, on `tier`.
fn world(scene: &Path, tier: Tier) -> Option<(World, Renderer)> {
    let mut renderer = headless_renderer()?;
    renderer.set_tier(tier).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, scene).unwrap_or_else(|e| panic!("{}: {e}", scene.display()));
    let renderer = world.remove_resource::<Renderer>().unwrap();
    Some((world, renderer))
}

/// How many frames each run draws.
const FRAMES: usize = 3;

fn frame(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn the_pass_list_is_the_graphs_and_inspecting_changes_nothing() {
    let Some(probe) = headless_renderer() else {
        return;
    };
    let tiers: &[Tier] = if probe.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    drop(probe);
    let scenes = ["demo_assets/level.ron", "lights_assets/level.ron"];
    for &tier in tiers {
        for scene in scenes {
            let path = samples().join(scene);
            let Some((world, mut renderer)) = self::world(&path, tier) else {
                return;
            };
            let what = format!("{scene} on {tier:?}");

            // Frames of the same scene run the same passes.
            let mut plain = frame(&mut renderer, &world);
            let passes = renderer.frame_passes();
            assert!(!passes.is_empty(), "{what}: no passes");
            let names: Vec<&str> = passes.iter().map(|p| p.name).collect();
            for _ in 1..FRAMES {
                plain = frame(&mut renderer, &world);
                let again: Vec<&str> = renderer.frame_passes().iter().map(|p| p.name).collect();
                assert_eq!(again, names, "{what}: the passes changed between frames");
            }

            // In the graph's order: a transient is read only after a pass wrote it.
            let mut written: HashSet<&str> = HashSet::new();
            for pass in &passes {
                for read in pass.reads.iter().filter(|t| t.inspectable) {
                    assert!(
                        written.contains(read.name),
                        "{what}: {} reads {} before any pass writes it",
                        pass.name,
                        read.name
                    );
                }
                written.extend(pass.writes.iter().map(|t| t.name));
            }

            // Inspect the last texture a pass writes that can be, in a second renderer drawing
            // the same frames from the start: its last frame is the first one's, and the copy
            // is the texture's size. (Frames differ from one another -- exposure adapts, history
            // accumulates -- so it is the same frame of two runs that is compared.)
            let Some((pass, texture)) = passes.iter().rev().find_map(|pass| {
                pass.writes
                    .iter()
                    .find(|t| t.inspectable)
                    .map(|t| (pass.name, t.name))
            }) else {
                panic!("{what}: nothing to inspect in {names:?}");
            };
            let (world, mut inspecting) = self::world(&path, tier).expect("made once already");
            inspecting.inspect_pass(Some(PassInspect {
                pass: pass.into(),
                texture: texture.into(),
            }));
            let mut inspected = frame(&mut inspecting, &world);
            for _ in 1..FRAMES {
                inspected = frame(&mut inspecting, &world);
            }
            let capture = inspecting
                .read_pass_capture()
                .unwrap_or_else(|| panic!("{what}: no copy of {texture} after {pass}"));
            let capture = capture.unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(capture.inspect.texture, texture);
            assert!(capture.image.width > 0 && capture.image.height > 0);
            assert_eq!(
                capture.image.rgba8.len(),
                (capture.image.width * capture.image.height * 4) as usize
            );
            assert!(
                plain.rgba8 == inspected.rgba8,
                "{what}: inspecting {texture} after {pass} changed the frame"
            );
            inspecting.inspect_pass(None);
            frame(&mut inspecting, &world);
            assert!(inspecting.read_pass_capture().is_none());
        }
    }
}
