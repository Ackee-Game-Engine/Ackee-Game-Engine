//! Preloading (Phase 32b, ABI 1.23 `asset_preload` and `asset_state`).
//!
//! Gameplay names an asset relative to the asset directory -- a prefab, a scene, a character,
//! a material, a model or an image -- and the engine decodes it and what it names on the I/O
//! workers ([`ackee_vfs::spawn_blocking`]) into the render asset cache, so that a later spawn
//! of it decodes nothing: the models (and the images inside them), the material files'
//! textures, sprite and particle images. Uploading to the GPU stays with the spawn, on the main
//! thread, so the GPU's handles are handed out in the order the frames ask for them whatever the
//! disk did.
//!
//! **It never changes what a frame holds.** A decode on a worker is the same function on the
//! same bytes as the decode a spawn would have done, so a spawn finds in the cache exactly what
//! it would have made. A spawn of something still preloading waits for it ([`wait_for`]) rather
//! than decoding it a second time, and a scene load waits for every preload in flight, so how
//! fast the disk was decides only how long a frame took. A fixed-step run (a replay, a parity
//! capture) also waits at the end of every frame for what is in flight ([`finish_preloads`]),
//! so that what [`ackee_scene::AssetPreloads`] says -- which a loading screen may draw -- is the
//! same on every run.
//!
//! **What is kept.** A preload belongs to the scene it was asked for in, and is let go once a
//! scene replaces that one (after the new scene has spawned, so whatever both use is still
//! there for it). Decoded models stay in the cache with every other parsed file, as they do
//! when a spawn loads them; material textures and images decoded for a preload and never
//! uploaded are dropped with it.
//!
//! The work comes in two halves. The first job reads the asset and lists what it names (a
//! prefab resolved exactly as a spawn resolves it); then each model, texture and image is a job
//! of its own, shared between the preloads that name it and skipped where the cache already has
//! it, so the workers decode in parallel and never wait on one another.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ackee_asset::{ColorSpace, ImageData};
use ackee_ecs::World;
use ackee_scene::format::{EntityDesc, MaterialDesc, SceneFile};
use ackee_scene::{AssetPreloads, PreloadState};
use ackee_vfs::Pending;

use crate::game::GameAssets;
use crate::texture_settings::LoadedTexture;

/// Lets preloads run in the background in a fixed-step run too, as they do in a wall-clock one,
/// instead of finishing at the end of every frame. For measuring what preloading saves; a run
/// with it no longer reproduces what [`ackee_scene::AssetPreloads`] says frame by frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackgroundPreloads;

/// One thing a preload decodes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Dependency {
    /// A glTF model, by the path the cache keeps it under (the proxy where there is one).
    Model(PathBuf),
    /// A material texture, in the colour space its slot reads it in; `downlevel` as the
    /// renderer's tier was when it was asked for.
    Texture(PathBuf, ColorSpace, bool),
    /// A sprite's, a particle system's or the UI's image.
    Image(PathBuf),
}

/// What a dependency's job hands back.
pub(crate) enum Decoded {
    /// Boxed: a model's data is most of a kilobyte of vectors' headers, the others a few words.
    Model(Result<Box<crate::game::DeferredModel>, ackee_asset::AssetError>),
    Texture(Result<LoadedTexture, ackee_asset::AssetError>),
    Image(Result<ImageData, ackee_asset::AssetError>),
}

/// One preload on its way: its listing job, then the dependencies it waits for.
struct InFlight {
    key: String,
    listing: Option<Pending<Result<Vec<Dependency>, String>>>,
    waiting: Vec<Dependency>,
    /// How many dependencies the listing started or joined: what the progress counts to.
    total: usize,
    failed: bool,
}

/// The engine's half of the preloads: the jobs in flight. A world resource.
#[derive(Default)]
pub(crate) struct PreloadJobs {
    in_flight: Vec<InFlight>,
    /// Every dependency job running, shared by the preloads that name it.
    decoding: HashMap<Dependency, Pending<Decoded>>,
    /// Dependencies that failed to decode, for the preloads that waited on them.
    failed: HashSet<Dependency>,
}

impl std::fmt::Debug for PreloadJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreloadJobs")
            .field("in_flight", &self.in_flight.len())
            .field("decoding", &self.decoding.len())
            .finish()
    }
}

/// Starts the preloads asked for this frame and moves the running ones along, without
/// waiting for anything. Runs in `Update`, after the scripts.
pub fn update_preloads(world: &mut World) {
    start_requests(world);
    advance(world, None, false);
}

/// Waits for every preload in flight and puts what they decoded in the cache.
pub fn finish_preloads(world: &mut World) {
    start_requests(world);
    advance(world, None, true);
}

/// Waits for one preload (by the path gameplay named), if it is in flight: what a spawn of it
/// does before it spawns. Preloads asked for in this frame are started first, so a spawn in the
/// frame of its own preload waits for that too.
pub fn wait_for(world: &mut World, path: &str) {
    let key = ackee_scene::preload::preload_key(path);
    let pending = world
        .resource::<AssetPreloads>()
        .and_then(|preloads| preloads.state(&key))
        == Some(PreloadState::Loading);
    if !pending {
        return;
    }
    start_requests(world);
    advance(world, Some(&key), true);
}

/// Whether any preload is in flight.
pub fn preloads_in_flight(world: &World) -> bool {
    world
        .resource::<PreloadJobs>()
        .is_some_and(|jobs| !jobs.in_flight.is_empty())
}

/// A scene has replaced the one before it (and has spawned): the preloads the old scene asked
/// for are let go, and what was decoded for them and never used with them.
pub fn release_scene_preloads(world: &mut World) {
    let gone = match world.resource_mut::<AssetPreloads>() {
        Some(preloads) => preloads.scene_replaced(),
        None => return,
    };
    if gone.is_empty() {
        return;
    }
    if let Some(jobs) = world.resource_mut::<PreloadJobs>() {
        // What is still in flight finishes into the cache as models do, but nothing waits for
        // it any more.
        jobs.in_flight.retain(|entry| !gone.contains(&entry.key));
    }
    crate::game::drop_preloaded_textures(world);
}

/// Starts a listing job for every preload asked for since the last look.
fn start_requests(world: &mut World) {
    let Some(requests) = world
        .resource_mut::<AssetPreloads>()
        .map(AssetPreloads::take_requests)
    else {
        return;
    };
    if requests.is_empty() {
        return;
    }
    let root = world
        .resource::<GameAssets>()
        .map_or_else(PathBuf::new, |assets| assets.root.clone());
    let downlevel = world
        .resource::<ackee_render::Renderer>()
        .is_some_and(|renderer| renderer.caps().tier == ackee_render::Tier::Downlevel);
    if world.resource::<PreloadJobs>().is_none() {
        world.insert_resource(PreloadJobs::default());
    }
    let jobs = world.resource_mut::<PreloadJobs>().expect("inserted above");
    for key in requests {
        let root = root.clone();
        let listed = key.clone();
        let listing = ackee_vfs::spawn_blocking(move || list(&root, &listed, downlevel));
        jobs.in_flight.push(InFlight {
            key,
            listing: Some(listing),
            waiting: Vec::new(),
            total: 0,
            failed: false,
        });
    }
}

/// Moves the preloads along: listings that are done start their dependencies, decoded
/// dependencies go into the cache, and preloads with nothing left to wait for are done. With
/// `block`, waits until everything (or the preload `only` names) is done.
fn advance(world: &mut World, only: Option<&str>, block: bool) {
    let Some(mut jobs) = world.remove_resource::<PreloadJobs>() else {
        return;
    };
    let waited_for = |entry: &InFlight| block && only.is_none_or(|key| key == entry.key);
    loop {
        // The listings: waited for where this call waits for their preload, polled otherwise.
        for entry in &mut jobs.in_flight {
            let listed = match (waited_for(entry), entry.listing.as_mut()) {
                (_, None) => None,
                (true, Some(_)) => entry.listing.take().map(Pending::wait),
                (false, Some(listing)) => listing.try_take(),
            };
            if let Some(listed) = listed {
                entry.listing = None;
                accept_listing(world, &mut jobs.decoding, entry, listed);
            }
        }
        // The dependencies: the ones waited for in a fixed order, the rest taken where done.
        let mut needed: Vec<Dependency> = match (block, only) {
            (false, _) => Vec::new(),
            (true, None) => jobs.decoding.keys().cloned().collect(),
            (true, Some(_)) => jobs
                .in_flight
                .iter()
                .filter(|entry| waited_for(entry))
                .flat_map(|entry| entry.waiting.iter().cloned())
                .collect(),
        };
        needed.sort_by_key(sort_key);
        needed.dedup();
        let mut finished = Vec::new();
        for dependency in needed {
            if let Some(pending) = jobs.decoding.remove(&dependency) {
                finished.push((dependency, pending.wait()));
            }
        }
        let mut ready: Vec<Dependency> = jobs
            .decoding
            .iter()
            .filter(|(_, pending)| pending.is_ready())
            .map(|(dependency, _)| dependency.clone())
            .collect();
        ready.sort_by_key(sort_key);
        for dependency in ready {
            if let Some(decoded) = jobs
                .decoding
                .get_mut(&dependency)
                .and_then(Pending::try_take)
            {
                jobs.decoding.remove(&dependency);
                finished.push((dependency, decoded));
            }
        }
        for (dependency, decoded) in finished {
            // A model's images in files of their own are material textures (ADR 0161), decoded
            // here as jobs of their own, which the preloads that waited for the model wait for
            // too.
            let images = match (&dependency, &decoded) {
                (Dependency::Model(_), Decoded::Model(Ok(model))) => {
                    crate::game::model_image_dependencies(world, &model.0, &model.1)
                }
                _ => Vec::new(),
            };
            if !store(world, &dependency, decoded) {
                jobs.failed.insert(dependency);
                continue;
            }
            for image in images {
                if crate::game::is_cached(world, &image) {
                    continue;
                }
                if !jobs.decoding.contains_key(&image) {
                    let job = image.clone();
                    jobs.decoding.insert(
                        image.clone(),
                        ackee_vfs::spawn_blocking(move || decode(&job)),
                    );
                }
                for entry in &mut jobs.in_flight {
                    if entry.waiting.contains(&dependency) && !entry.waiting.contains(&image) {
                        entry.waiting.push(image.clone());
                        entry.total += 1;
                    }
                }
            }
        }
        // The preloads with nothing left to wait for.
        let decoding = &jobs.decoding;
        let failed = &jobs.failed;
        let mut done = Vec::new();
        jobs.in_flight.retain_mut(|entry| {
            if entry.listing.is_some() {
                return true;
            }
            entry.waiting.retain(|dependency| {
                entry.failed |= failed.contains(dependency);
                decoding.contains_key(dependency)
            });
            if !entry.waiting.is_empty() {
                return true;
            }
            done.push((entry.key.clone(), entry.failed));
            false
        });
        if let Some(preloads) = world.resource_mut::<AssetPreloads>() {
            for entry in &jobs.in_flight {
                if entry.listing.is_none() {
                    let total = entry.total as u32;
                    preloads.set_decoded(&entry.key, total - entry.waiting.len() as u32, total);
                }
            }
            for (key, failed) in &done {
                let state = match failed {
                    true => PreloadState::Failed,
                    false => PreloadState::Ready,
                };
                preloads.set_state(key, state);
            }
        }
        let waiting_on = jobs.in_flight.iter().any(waited_for)
            || (block && only.is_none() && !jobs.decoding.is_empty());
        if !waiting_on {
            break;
        }
    }
    if jobs.decoding.is_empty() && jobs.in_flight.is_empty() {
        jobs.failed.clear();
    }
    world.insert_resource(jobs);
}

/// A listing came back: its dependencies the cache lacks are started (or joined, where another
/// preload already started them).
fn accept_listing(
    world: &World,
    decoding: &mut HashMap<Dependency, Pending<Decoded>>,
    entry: &mut InFlight,
    listed: Result<Vec<Dependency>, String>,
) {
    let dependencies = match listed {
        Ok(dependencies) => dependencies,
        Err(error) => {
            ackee_core::log::error!(asset = %entry.key, %error, "cannot preload");
            entry.failed = true;
            return;
        }
    };
    for dependency in dependencies {
        if crate::game::is_cached(world, &dependency) {
            continue;
        }
        if !decoding.contains_key(&dependency) {
            let job = dependency.clone();
            decoding.insert(
                dependency.clone(),
                ackee_vfs::spawn_blocking(move || decode(&job)),
            );
        }
        if !entry.waiting.contains(&dependency) {
            entry.waiting.push(dependency);
        }
    }
    entry.total = entry.waiting.len();
}

fn sort_key(dependency: &Dependency) -> (u8, PathBuf, u8) {
    match dependency {
        Dependency::Model(path) => (0, path.clone(), 0),
        Dependency::Texture(path, space, downlevel) => (
            1,
            path.clone(),
            (*space == ColorSpace::Srgb) as u8 * 2 + *downlevel as u8,
        ),
        Dependency::Image(path) => (2, path.clone(), 0),
    }
}

/// Puts a decoded dependency in the cache; false where it failed (logged).
fn store(world: &mut World, dependency: &Dependency, decoded: Decoded) -> bool {
    match (dependency, decoded) {
        (Dependency::Model(path), Decoded::Model(model)) => {
            crate::game::store_preloaded_model(world, path, model.map(|model| *model))
        }
        (Dependency::Texture(path, space, downlevel), Decoded::Texture(texture)) => {
            crate::game::store_preloaded_texture(world, path, *space, *downlevel, texture)
        }
        (Dependency::Image(path), Decoded::Image(image)) => {
            crate::game::store_preloaded_image(world, path, image)
        }
        _ => unreachable!("a dependency decodes into its own kind"),
    }
}

/// Decodes one dependency, on an I/O worker.
fn decode(dependency: &Dependency) -> Decoded {
    match dependency {
        Dependency::Model(path) => {
            Decoded::Model(ackee_asset::load_gltf_deferred(path).map(Box::new))
        }
        Dependency::Texture(path, space, downlevel) => Decoded::Texture(
            crate::texture_settings::load_material_texture(path, *space, *downlevel),
        ),
        Dependency::Image(path) => Decoded::Image(ackee_asset::load_image(path)),
    }
}

const MODEL_EXTENSIONS: [&str; 2] = ["gltf", "glb"];

/// What an asset names, on an I/O worker: the first half of a preload.
fn list(root: &Path, key: &str, downlevel: bool) -> Result<Vec<Dependency>, String> {
    let path = root.join(key);
    if !ackee_vfs::is_file(&path) {
        return Err(format!("`{}` is not a file", path.display()));
    }
    let mut out = Listing {
        root,
        downlevel,
        dependencies: Vec::new(),
        seen: HashSet::new(),
    };
    let lower = key.to_ascii_lowercase();
    let extension = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if MODEL_EXTENSIONS.contains(&extension) {
        out.model(key);
    } else if lower.ends_with(".character.ron") {
        out.character(key);
    } else if lower.ends_with(".material.ron") {
        out.material_file(key);
    } else if extension == "ron" {
        // A scene names its entities; a prefab is one entity. A prefab read as a scene has no
        // entities (the fields it has are not a scene's), so that is how the two are told apart.
        let scene = SceneFile::load(&path).map_err(|e| e.to_string())?;
        let entities = match scene.entities.is_empty() {
            false => scene.entities,
            // Resolved exactly as a spawn of it is (`process_requests`).
            true => vec![EntityDesc {
                prefab: Some(key.to_owned()),
                ..Default::default()
            }],
        };
        let resolved = SceneFile {
            entities,
            ..Default::default()
        }
        .resolve_prefabs(root)
        .map_err(|e| e.to_string())?;
        for entity in &resolved.entities {
            entity.visit(&mut |e| out.entity(e));
        }
    } else if ackee_asset::TEXTURE_EXTENSIONS.contains(&extension) {
        out.push(Dependency::Image(path));
    } else {
        return Err(format!("`{key}` is not an asset a preload knows"));
    }
    Ok(out.dependencies)
}

struct Listing<'a> {
    root: &'a Path,
    downlevel: bool,
    dependencies: Vec<Dependency>,
    seen: HashSet<Dependency>,
}

impl Listing<'_> {
    fn push(&mut self, dependency: Dependency) {
        if self.seen.insert(dependency.clone()) {
            self.dependencies.push(dependency);
        }
    }

    /// A model, by the path the cache keeps it under, and its levels of detail.
    fn model(&mut self, file: &str) {
        let path = self.root.join(file);
        self.push(Dependency::Model(crate::game::mesh_source(&path)));
        if let Ok(settings) = ackee_scene::format::ModelSettings::load_for(&path) {
            for level in &settings.lods {
                if let Some(model) = &level.model {
                    let level_path = self.root.join(model);
                    self.push(Dependency::Model(crate::game::mesh_source(&level_path)));
                }
                if let Some(material) = &level.material {
                    self.material_file(material);
                }
            }
        }
    }

    fn character(&mut self, file: &str) {
        let Ok(character) = ackee_scene::character::CharacterAsset::load(&self.root.join(file))
        else {
            // A spawn says why; the preload leaves it to it.
            return;
        };
        self.model(&character.model);
        for level in &character.lods {
            self.model(&level.model);
        }
        for clips in &character.animations {
            self.model(clips);
        }
        for material in character.materials.values() {
            self.material_file(material);
        }
    }

    fn material_file(&mut self, file: &str) {
        if let Ok(material) = MaterialDesc::load(&self.root.join(file)) {
            self.material(&material);
        }
    }

    fn material(&mut self, material: &MaterialDesc) {
        if let Some(file) = &material.asset {
            self.material_file(file);
        }
        for (file, space) in crate::game::material_texture_spaces(material) {
            self.push(Dependency::Texture(
                self.root.join(file),
                space,
                self.downlevel,
            ));
        }
    }

    fn entity(&mut self, entity: &EntityDesc) {
        if let Some(model) = entity.mesh.as_ref().and_then(|mesh| mesh.model()) {
            self.model(model);
        }
        if let Some(character) = &entity.character {
            self.character(&character.asset);
        }
        if let Some(material) = &entity.material {
            self.material(material);
        }
        if let Some(model) = entity
            .particles
            .as_ref()
            .and_then(|p| p.mesh.as_ref())
            .and_then(|m| m.mesh.model())
        {
            self.model(model);
        }
        let images = [
            entity.sprite.as_ref().and_then(|s| s.texture.as_deref()),
            entity.particles.as_ref().and_then(|p| p.texture.as_deref()),
            entity
                .particles
                .as_ref()
                .and_then(|p| p.trail.as_ref())
                .and_then(|t| t.texture.as_deref()),
            entity.trail.as_ref().and_then(|t| t.texture.as_deref()),
        ];
        for image in images.into_iter().flatten() {
            self.push(Dependency::Image(self.root.join(image)));
        }
    }
}
