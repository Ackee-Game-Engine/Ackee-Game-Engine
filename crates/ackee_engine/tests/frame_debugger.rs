//! The frame debugger (Phase 47c).
//!
//! **The pass list, for every parity sample on both tiers.** Each row of `samples/parity.toml`
//! is started as a game is (its scene, with its row's graphics settings laid over it) and its
//! frames drawn headless; the passes the debugger lists are checked against expectations that
//! do not come from the render graph itself:
//!
//! - what the scene asks for: a pass drawing shadows when a light casts them and none when no
//!   light does, the light cull on the Full tier when the scene has local lights and never on
//!   the Downlevel tier, and the frame ending in a pass that writes the output;
//! - the graph's rules, checked from the list alone: every pass once, and a transient read only
//!   after a pass wrote it;
//! - a reviewed record of each row's passes, `tests/frame_passes/<row>.<tier>.txt`, kept with
//!   the GPU features it was taken on. A change to what a frame draws shows there as a diff to
//!   review; `ACKEE_BLESS=1` writes the records again. On a GPU with other features the record
//!   is not compared, and the test says so.
//!
//! **Inspecting changes nothing.** A transient texture, an imported one (a shadow map, the
//! depth buffer) and a buffer (the light clusters) are each copied out after their pass while
//! the same frames are drawn, and the frame is the same as without.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin, load_scene_file};
use ackee_engine::prelude::*;
use ackee_engine::render::graph::{PassInfo, PassInspect, PassTexture, ResourceKind};
use ackee_engine::render::{PassView, RenderError, Tier};
use ackee_engine::scene::format::SceneFile;
use ackee_project::parity::ParityTable;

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

fn records() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frame_passes")
}

/// The tiers this GPU draws on: both where it has the Full tier.
fn tiers() -> Option<Vec<Tier>> {
    let probe = headless_renderer()?;
    Some(if probe.caps().tier == Tier::Full {
        vec![Tier::Full, Tier::Downlevel]
    } else {
        vec![Tier::Downlevel]
    })
}

/// The GPU features a record depends on, as one line.
fn features(renderer: &Renderer) -> String {
    let caps = renderer.caps();
    format!(
        "tier {:?}, ray query {}, mesh shaders {}, mega geometry {}, gpu driven {}",
        caps.tier, caps.ray_query, caps.mesh_shaders, caps.mega_geometry, caps.gpu_driven
    )
}

/// A parity row's scene: the project's `[game] scene`, if it has one.
fn scene_of(row: &str, project: &str) -> Option<PathBuf> {
    let dir = samples().join(format!("{project}_rust"));
    let project = ackee_project::Project::load(&dir).unwrap_or_else(|e| panic!("{row}: {e}"));
    let game = project.manifest.game.as_ref()?;
    Some(ackee_project::normalize(&dir.join(&game.scene)).unwrap())
}

/// A row started as a game is, with its graphics settings, and drawn `frames` times.
fn run_row(
    scene: &Path,
    graphics: &std::collections::BTreeMap<String, f32>,
    tier: Tier,
    frames: usize,
) -> Simulation {
    let mut renderer = headless_renderer().expect("found once already");
    renderer.set_tier(tier).unwrap();
    let saves = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/frame_debugger/saves");
    std::fs::create_dir_all(&saves).unwrap();
    let mut app = App::new();
    ackee_engine::render::insert_renderer(app.world_mut(), renderer);
    // The row's settings by name, as `ACKEE_GRAPHICS` hands them to a parity run: over the
    // blend, as an options menu's are. A texture budget changes what loads, not what draws.
    app.world_mut()
        .insert_resource(ackee_engine::scene::GraphicsOverrides(
            graphics
                .iter()
                .filter(|(name, _)| *name != "texture_budget_mb")
                .map(|(name, value)| (name.clone(), *value))
                .collect(),
        ));
    let root = scene.parent().unwrap().to_path_buf();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root,
            scene: scene.to_path_buf(),
            save_dir: saves,
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().expect("the scene starts");
    for _ in 0..frames {
        sim.step().unwrap();
    }
    sim
}

fn passes_of(sim: &Simulation) -> (Vec<PassInfo>, String) {
    let renderer = sim.world().resource::<Renderer>().expect("a renderer");
    (renderer.frame_passes(), features(renderer))
}

/// The record's text: the features line, then a pass a line with its group, reads and writes.
fn record_text(features: &str, passes: &[PassInfo]) -> String {
    let list = |list: &[PassTexture]| list.iter().map(|t| t.name).collect::<Vec<_>>().join(", ");
    let mut out = format!("# {features}\n");
    for pass in passes {
        out += &format!(
            "{} [{}] reads ({}) writes ({})\n",
            pass.name,
            pass.group,
            list(&pass.reads),
            list(&pass.writes)
        );
    }
    out
}

/// What the scene asks for, checked against the passes.
fn check_against_the_scene(what: &str, scene: &SceneFile, tier: Tier, passes: &[PassInfo]) {
    let mut casts_shadows = false;
    let mut local_lights = false;
    let mut directional = false;
    for entity in &scene.entities {
        entity.visit(&mut |e| {
            directional |= e.directional_light.is_some();
            if e.directional_light.as_ref().is_some_and(|l| l.shadows)
                || e.spot_light.as_ref().is_some_and(|l| l.shadows)
                || e.point_light.as_ref().is_some_and(|l| l.shadows)
            {
                casts_shadows = true;
            }
            if e.spot_light.is_some() || e.point_light.is_some() {
                local_lights = true;
            }
        });
    }
    // A scene with no directional light is lit by the renderer's default sun, which casts
    // shadows.
    casts_shadows |= !directional;
    let names: Vec<&str> = passes.iter().map(|p| p.name).collect();
    let writes = |name: &str| {
        passes
            .iter()
            .any(|p| p.writes.iter().any(|t| t.name == name))
    };
    if casts_shadows {
        assert!(
            writes("cascade shadow maps") || writes("spot and point shadow maps"),
            "{what}: a light casts shadows, but no pass draws a shadow map: {names:?}"
        );
    } else {
        assert!(
            !writes("cascade shadow maps") && !writes("spot and point shadow maps"),
            "{what}: no light casts shadows, but shadow maps are drawn: {names:?}"
        );
    }
    match tier {
        Tier::Downlevel => assert!(
            !names.contains(&"light cull"),
            "{what}: the Downlevel tier has no compute, yet culls lights on the GPU"
        ),
        Tier::Full if local_lights => assert!(
            names.contains(&"light cull"),
            "{what}: local lights on the Full tier are culled on the GPU: {names:?}"
        ),
        Tier::Full => {}
    }
    assert!(writes("output"), "{what}: nothing writes the output");
    let last = passes.last().expect("a frame has passes");
    assert!(
        last.writes.iter().any(|t| t.kind == ResourceKind::Imported),
        "{what}: the frame ends in {}, which writes nothing imported",
        last.name
    );
    // The graph's rules, from the list alone.
    let mut seen = HashSet::new();
    let mut written: HashSet<&str> = HashSet::new();
    for pass in passes {
        assert!(seen.insert(pass.name), "{what}: {} runs twice", pass.name);
        for read in pass
            .reads
            .iter()
            .filter(|t| t.kind == ResourceKind::Transient)
        {
            assert!(
                written.contains(read.name),
                "{what}: {} reads {} before any pass writes it",
                pass.name,
                read.name
            );
        }
        written.extend(pass.writes.iter().map(|t| t.name));
    }
}

#[test]
fn every_parity_samples_passes_are_what_its_scene_asks_for() {
    let Some(tiers) = tiers() else {
        return;
    };
    let table = ParityTable::load(&samples().join("parity.toml")).unwrap();
    let bless = std::env::var_os("ACKEE_BLESS").is_some();
    let mut checked = 0;
    let mut not_compared = Vec::new();
    for row in &table.samples {
        let Some(scene_path) = scene_of(&row.name, row.project_name()) else {
            // A sample whose module builds its world in code (spinner) has no scene to start.
            eprintln!("{}: no scene file; its passes are its module's", row.name);
            continue;
        };
        // With its prefabs' contents in place: a lantern prefab's light is the scene's light.
        let scene = SceneFile::load(&scene_path)
            .and_then(|scene| scene.resolve_prefabs(scene_path.parent().unwrap()))
            .unwrap_or_else(|e| panic!("{}: {e}", row.name));
        for &tier in &tiers {
            let what = format!("{} on {tier:?}", row.name);
            let sim = run_row(&scene_path, &row.graphics, tier, 3);
            let (passes, features) = passes_of(&sim);
            drop(sim);
            assert!(!passes.is_empty(), "{what}: no passes");
            check_against_the_scene(&what, &scene, tier, &passes);
            let text = record_text(&features, &passes);
            let file = records().join(format!("{}.{tier:?}.txt", row.name).to_lowercase());
            if bless {
                std::fs::create_dir_all(records()).unwrap();
                std::fs::write(&file, &text).unwrap();
            } else {
                let recorded = std::fs::read_to_string(&file)
                    .unwrap_or_else(|_| {
                        panic!(
                            "{what}: no record at {}; run with ACKEE_BLESS=1",
                            file.display()
                        )
                    })
                    .replace('\r', "");
                if recorded.lines().next() == text.lines().next() {
                    assert_eq!(
                        recorded,
                        text,
                        "{what}: the passes differ from {}; review the change and run with \
                         ACKEE_BLESS=1",
                        file.display()
                    );
                } else {
                    not_compared.push(what.clone());
                }
            }
            checked += 1;
        }
    }
    if !not_compared.is_empty() {
        eprintln!(
            "these records were taken on a GPU with other features, so only the scenes' \
             expectations were checked: {not_compared:?}"
        );
    }
    assert!(checked >= 20, "only {checked} rows ran");
}

/// The scene with its renderer, on `tier`, drawn directly: the same frames every run, which
/// is what comparing two runs needs.
fn world(scene: &Path, tier: Tier) -> Option<(World, Renderer)> {
    let mut renderer = headless_renderer()?;
    renderer.set_tier(tier).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, scene).unwrap_or_else(|e| panic!("{}: {e}", scene.display()));
    let renderer = world.remove_resource::<Renderer>().unwrap();
    Some((world, renderer))
}

/// How many frames each inspecting run draws.
const FRAMES: usize = 3;

fn frame(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn inspecting_a_texture_an_import_or_a_buffer_changes_nothing() {
    let Some(tiers) = tiers() else {
        return;
    };
    for &tier in &tiers {
        for scene in ["demo_assets/level.ron", "lights_assets/level.ron"] {
            let path = samples().join(scene);
            let Some((world, mut renderer)) = self::world(&path, tier) else {
                return;
            };
            let mut plain = frame(&mut renderer, &world);
            for _ in 1..FRAMES {
                plain = frame(&mut renderer, &world);
            }
            let passes = renderer.frame_passes();
            let what = format!("{scene} on {tier:?}");
            // One of each kind there is: the last transient a pass writes, an imported
            // texture a pass writes (a shadow map or a depth buffer), and a buffer.
            let mut asks: Vec<(ResourceKind, PassInspect)> = Vec::new();
            for kind in [
                ResourceKind::Transient,
                ResourceKind::Imported,
                ResourceKind::Buffer,
            ] {
                let found = passes.iter().rev().find_map(|pass| {
                    pass.writes
                        .iter()
                        .find(|t| t.kind == kind && t.inspectable)
                        .map(|t| PassInspect {
                            pass: pass.name.into(),
                            texture: t.name.into(),
                        })
                });
                if let Some(inspect) = found {
                    asks.push((kind, inspect));
                }
            }
            assert!(
                asks.iter().any(|(k, _)| *k == ResourceKind::Transient)
                    && asks.iter().any(|(k, _)| *k == ResourceKind::Imported),
                "{what}: nothing of a kind to inspect: {asks:?}"
            );
            if tier == Tier::Full && scene.starts_with("lights") {
                assert!(
                    asks.iter().any(|(k, _)| *k == ResourceKind::Buffer),
                    "{what}: the light clusters' buffer is there to inspect on the Full tier"
                );
            }
            for (kind, inspect) in asks {
                let (world, mut inspecting) = self::world(&path, tier).expect("made once already");
                inspecting.inspect_pass(Some(inspect.clone()));
                let mut inspected = frame(&mut inspecting, &world);
                for _ in 1..FRAMES {
                    inspected = frame(&mut inspecting, &world);
                }
                let capture = inspecting
                    .read_pass_capture()
                    .unwrap_or_else(|| panic!("{what}: no copy of {inspect:?}"))
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(capture.inspect(), &inspect);
                match (kind, &capture) {
                    (ResourceKind::Buffer, PassView::Buffer(buffer)) => {
                        assert!(
                            !buffer.bytes.is_empty() && buffer.size >= buffer.bytes.len() as u64
                        );
                    }
                    (_, PassView::Image(image)) => {
                        assert!(image.image.width > 0 && image.image.height > 0);
                        assert_eq!(
                            image.image.rgba8.len(),
                            (image.image.width * image.image.height * 4) as usize
                        );
                    }
                    other => panic!("{what}: {other:?}"),
                }
                assert!(
                    plain.rgba8 == inspected.rgba8,
                    "{what}: inspecting {} after {} changed the frame",
                    inspect.texture,
                    inspect.pass
                );
                inspecting.inspect_pass(None);
                frame(&mut inspecting, &world);
                assert!(inspecting.read_pass_capture().is_none());
            }
        }
    }
}
