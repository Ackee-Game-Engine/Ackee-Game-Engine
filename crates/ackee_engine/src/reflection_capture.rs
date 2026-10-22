//! Captured reflection probes (Phase 50f): a probe's surroundings rasterized from its position
//! into a cube at bake time, for the Downlevel tier, which has no voxel clipmap to trace
//! probes from.
//!
//! A reflection probe that names a `captured` file is captured by `ackee bake --reflections`
//! (or the editor's Capture Reflections): the scene drawn six times from the probe's centre
//! with the real renderer ([`ackee_render::Renderer::capture_cube`]), each face in linear light
//! before tone mapping, then prefiltered on the CPU the way a sky is cooked -- a GGX lobe a mip
//! and the irradiance as harmonics -- and written as a cooked environment, which `ackee cook`
//! packs as it is. At run time the Downlevel tier lights a camera inside the probe's box from
//! it, in place of the sky's specular cube and harmonics; the Full tier traces its probes as it
//! always has and leaves the file unread. A scene whose probes name no file is unchanged on
//! both tiers.

use std::path::{Path, PathBuf};

use ackee_asset::environment::{Environment, EnvironmentSettings};
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_render::Renderer;

/// Texels across a captured cube's face: what the traced probes have (64) and a step finer,
/// since a captured cube is drawn once and read for the life of the build.
pub const CAPTURE_SIZE: u32 = 128;

/// The file a reflection probe's captured cube is written to and read from, relative to the
/// asset directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectionCapture {
    pub path: String,
}

impl Component for ReflectionCapture {}

/// One probe captured.
#[derive(Debug, Clone)]
pub struct Captured {
    pub entity: Entity,
    /// Where it was written.
    pub path: PathBuf,
    pub position: Vec3,
    pub environment: Environment,
}

/// How a captured cube is prefiltered: a GGX lobe a mip as the sky's specular cube has, and
/// a skybox small enough not to matter (nothing draws it).
fn settings() -> EnvironmentSettings {
    EnvironmentSettings {
        skybox_size: 8,
        specular_size: CAPTURE_SIZE,
        specular_mips: 5,
        samples: 64,
    }
}

/// Captures every reflection probe in `world` that names a file: draws its cube with the
/// world's renderer, prefilters it, writes it under `asset_root`, and gives it to the renderer
/// so the frame after uses it. In entity order.
pub fn capture_probes(world: &mut World, asset_root: &Path) -> Result<Vec<Captured>, String> {
    let mut probes: Vec<(Entity, Vec3, String)> = world
        .query_ref::<(Entity, &ackee_render::ReflectionProbe, &ReflectionCapture)>()
        .map(|(entity, _, capture)| {
            let at = ackee_scene::hierarchy::world_transform(world, entity)
                .map_or(Vec3::ZERO, |t| t.translation);
            (entity, at, capture.path.clone())
        })
        .collect();
    probes.sort_by_key(|(entity, ..)| entity.to_bits());
    let Some(mut renderer) = world.remove_resource::<Renderer>() else {
        return Err("capturing reflection probes needs a renderer".into());
    };
    let mut captured = Vec::new();
    let mut result = Ok(());
    for (entity, position, path) in probes {
        // A probe does not light its own capture: the cube it had (or none) is taken away
        // first, so a second capture is not the first one reflected in itself.
        renderer.set_captured_probe(entity, None);
        let cube = match renderer.capture_cube(world, position, CAPTURE_SIZE) {
            Ok(cube) => cube,
            Err(error) => {
                result = Err(format!("cannot capture the probe at {position}: {error}"));
                break;
            }
        };
        let environment = Environment::from_fn(|d| cube.sample(d), settings());
        let file = asset_root.join(&path);
        if let Some(parent) = file.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            result = Err(format!("cannot create `{}`: {error}", parent.display()));
            break;
        }
        if let Err(error) =
            std::fs::write(&file, ackee_asset::cooked::encode_environment(&environment))
        {
            result = Err(format!("cannot write `{}`: {error}", file.display()));
            break;
        }
        captured.push(Captured {
            entity,
            path: file,
            position,
            environment,
        });
    }
    for probe in &captured {
        renderer.set_captured_probe(probe.entity, Some(&probe.environment));
    }
    world.insert_resource(renderer);
    result.map(|()| captured)
}

/// A scene file's reflection probes, captured in a world of their own with a renderer of its
/// own: what `ackee bake --reflections` runs. The scene's paths are relative to its directory.
/// Needs a GPU.
pub fn capture_scene_file(scene: &Path) -> Result<Vec<Captured>, String> {
    let text = std::fs::read_to_string(scene)
        .map_err(|e| format!("cannot read `{}`: {e}", scene.display()))?;
    let file = ackee_scene::format::SceneFile::parse(&text, scene).map_err(|e| e.to_string())?;
    let root = scene.parent().unwrap_or(Path::new(".")).to_path_buf();
    let renderer = pollster::block_on(Renderer::headless(CAPTURE_SIZE, CAPTURE_SIZE))
        .map_err(|e| format!("capturing reflection probes needs a GPU: {e}"))?;
    let mut world = World::new();
    world.insert_resource(crate::game::GameAssets {
        root: root.clone(),
        scene: scene.to_path_buf(),
        save_dir: root.join("saves"),
    });
    ackee_render::insert_renderer(&mut world, renderer);
    crate::game::spawn_scene(&mut world, &file, &root).map_err(|e| e.to_string())?;
    ackee_scene::hierarchy::propagate_transforms(&mut world);
    crate::render_volumes::update_render_volumes(&mut world);
    // A frame first, so what loads on the first frame (the sky, streamed textures) is in.
    if let Some(mut renderer) = world.remove_resource::<Renderer>() {
        let drawn = renderer.render_world(&world);
        world.insert_resource(renderer);
        drawn.map_err(|e| e.to_string())?;
    }
    capture_probes(&mut world, &root)
}

/// Loads a probe's captured cube, if its file is there, and gives it to the renderer: what a
/// scene does as it spawns the probe.
pub(crate) fn load_captured(world: &mut World, entity: Entity, asset_root: &Path, path: &str) {
    let _ = world.insert(
        entity,
        ReflectionCapture {
            path: path.to_owned(),
        },
    );
    if ackee_render::is_headless(world) {
        return;
    }
    match ackee_asset::load_environment(asset_root.join(path)) {
        Ok(environment) => {
            if let Some(renderer) = world.resource_mut::<Renderer>() {
                renderer.set_captured_probe(entity, Some(&environment));
            }
        }
        // Not captured yet: the probe works as it did on the Full tier and does nothing on the
        // Downlevel one, and `ackee bake --reflections` makes the file.
        Err(error) => ackee_core::log::warn!(%error, "a reflection probe's captured cube"),
    }
}
