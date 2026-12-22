//! Terrain foliage in a game: the layers a terrain's manifest names, grown around the views.
//!
//! When a terrain spawns, its grass and tree layers (`*.foliage.ron`) load with their meshes
//! and materials into a [`GpuFoliage`](ackee_render::GpuFoliage) drawn by a `FoliageRenderer`
//! on the terrain entity; a layer with an `impostor` has one baked from its last level of
//! detail (Phase 51g), drawn in the distance and cross-faded with it. Every frame, after
//! streaming:
//! - grass patches of loaded tiles within a layer's cull distance of a view are generated
//!   ([`ackee_terrain::foliage::scatter_grass`]) and uploaded, nearest first, at most
//!   [`MAX_PATCHES_PER_FRAME`] a frame; patches farther than the cull distance plus
//!   [`PATCH_HYSTERESIS`], or on tiles that were evicted, are dropped;
//! - each loaded tile's painted trees are placed per tree layer the same way, the standing ones
//!   in one patch and the felled ones ([`TerrainTrees`]) in another, so that a tree on its way
//!   down costs its few neighbours on the ground and not the whole wood;
//! - the wind's time advances.
//!
//! Tree colliders come with the tile's height field (see `terrain_physics`).
//!
//! This is also where the frame's wind reaches the renderer ([`feed_wind`]), what is falling
//! out of the sky with it ([`feed_precipitation`]), what is overhead ([`feed_clouds`]) and what
//! all of that has left on the ground ([`feed_surface_state`]), terrain or no terrain: it is the
//! one system that runs every frame with the renderer in hand and a clock beside it, and the
//! wind it feeds is the same wind the foliage sways in, the rain leans in and the clouds
//! travel on.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_render::{
    FoliageDesc, FoliageImpostor, FoliageInstanceDesc, FoliageLayerDesc, FoliageLeaf,
    FoliageLodDesc, FoliageRenderer, GpuImpostor, GpuMesh, ImpostorSettings, Material, Renderer,
};
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::felled::fallen_pose;
use ackee_terrain::foliage::{
    FoliageInstance, FoliageLayer, PATCH_CELLS, place_tree, scatter_grass,
};
use ackee_terrain::{
    CELL_RESOLUTION, Terrain, TerrainLayout, TerrainManifest, TerrainQuery, TerrainTrees, TreeId,
};

use crate::terrain_physics::streaming_sources;
use crate::terrain_streaming::TerrainStream;

/// Grass patches generated per frame, at most.
pub const MAX_PATCHES_PER_FRAME: usize = 8;
/// How much farther than its cull distance a patch stays uploaded.
pub const PATCH_HYSTERESIS: f32 = 16.0;

/// A terrain's foliage layers: what the manifest names, and what the GPU holds.
#[derive(Debug, Default)]
pub struct TerrainFoliage {
    /// Grass layers: the layer, and the splat layer it grows on.
    pub grass: Vec<(FoliageLayer, Option<usize>)>,
    /// Tree layers by index (`None` where the file didn't load).
    pub trees: Vec<Option<FoliageLayer>>,
    /// The render layer of each grass layer, then each tree layer.
    render_layers: Vec<Option<usize>>,
    /// Materials to release with the terrain.
    pub(crate) materials: Vec<Handle>,
    /// Impostors baked for its layers, to release with it.
    pub(crate) impostors: Vec<ackee_core::Handle<GpuImpostor>>,
    /// Uploaded patches by key.
    uploaded: HashSet<u64>,
    /// The tree patches that were uploaded after a tree of their tile was felled, with the
    /// [`TerrainTrees::revision`] they show. One that is not here shows the tile as painted.
    revisions: HashMap<u64, u32>,
    /// Patches of felled trees drawn while one was still falling.
    moving: HashSet<u64>,
}

type Handle = ackee_core::Handle<Material>;

impl Component for TerrainFoliage {}

impl TerrainFoliage {
    /// The render layer of tree layer `index`, where it loaded (painted foliage's types are
    /// tree layers, Phase 77f).
    /// Impostors baked for its layers.
    pub fn impostor_count(&self) -> usize {
        self.impostors.len()
    }

    pub(crate) fn render_layer(&self, index: usize) -> Option<usize> {
        self.render_layers
            .get(self.grass.len() + index)
            .copied()
            .flatten()
    }
}

/// Loads the foliage layers a manifest names (relative to `asset_root`). Layers that don't
/// load are logged and left out.
pub fn load_foliage_layers(manifest: &TerrainManifest, asset_root: &Path) -> TerrainFoliage {
    let load = |file: &str| match FoliageLayer::load(&asset_root.join(file)) {
        Ok(layer) => Some(layer),
        Err(error) => {
            ackee_core::log::warn!(%error, "cannot load a foliage layer");
            None
        }
    };
    let grass = manifest
        .grass
        .iter()
        .filter_map(|grass| {
            let layer = load(&grass.foliage)?;
            let splat = match &grass.layer {
                Some(name) => Some(manifest.layer_index(name)?),
                None => None,
            };
            Some((layer, splat))
        })
        .collect();
    let trees = manifest.trees.iter().map(|file| load(file)).collect();
    TerrainFoliage {
        grass,
        trees,
        ..Default::default()
    }
}

/// Creates a terrain's foliage on the GPU: every layer's meshes and materials (through
/// `load_lod`, which gives a glTF file's first primitive and its material).
pub(crate) fn create_foliage_renderer(
    world: &mut World,
    entity: Entity,
    (foliage, ground): (&mut TerrainFoliage, Option<ackee_render::FoliageGround>),
    asset_root: &std::path::Path,
    mut load_lod: impl FnMut(&mut World, &str) -> Option<(ackee_core::Handle<GpuMesh>, Handle)>,
) {
    if ackee_render::is_headless(world) {
        return;
    }
    let all: Vec<Option<FoliageLayer>> = foliage
        .grass
        .iter()
        .map(|(layer, _)| Some(layer.clone()))
        .chain(foliage.trees.iter().cloned())
        .collect();
    let mut desc = FoliageDesc {
        ground,
        ..Default::default()
    };
    foliage.render_layers.clear();
    for layer in all {
        let Some(layer) = layer else {
            foliage.render_layers.push(None);
            continue;
        };
        let mut lods = Vec::new();
        for lod in layer.lods.iter().take(ackee_render::MAX_FOLIAGE_LODS) {
            if let Some((mesh, material)) = load_lod(world, &lod.mesh) {
                // A seasonal tint (Phase 53e): the layer's materials take the parameter.
                if let Some(name) = layer.tint_parameter.as_deref()
                    && let Some(renderer) = world.resource_mut::<ackee_render::Renderer>()
                    && let Some(mut desc) = renderer.material_desc(material).cloned()
                {
                    desc.base_color_parameter = renderer.material_parameter_slot(name);
                    renderer.update_material(material, desc);
                }
                foliage.materials.push(material);
                lods.push(FoliageLodDesc {
                    mesh,
                    material,
                    distance: lod.distance,
                });
            }
        }
        if lods.is_empty() {
            foliage.render_layers.push(None);
            continue;
        }
        // An impostor of the last level of detail, or the one the layer names: through the tool jobs where the world asks
        // for that (Phase 77a, held to the CPU's rays as 57f's are), else baked by the renderer
        // with its next frame.
        let level = layer
            .impostor
            .and_then(|i| i.level)
            .map_or(lods.len().saturating_sub(1), |level| {
                (level as usize).min(lods.len().saturating_sub(1))
            });
        let baking = world
            .resource::<crate::impostors::ImpostorBaking>()
            .copied()
            .zip(
                world
                    .resource::<crate::game::GameAssets>()
                    .map(|a| a.root.clone()),
            )
            .zip(layer.lods.get(level).map(|l| l.mesh.clone()));
        let impostor = match (layer.impostor, lods.get(level)) {
            (Some(settings), Some(last)) => {
                let roughness = world
                    .resource::<Renderer>()
                    .and_then(|renderer| renderer.material_desc(last.material))
                    .map_or(0.85, |desc| desc.roughness);
                let wanted = ImpostorSettings {
                    frames: settings.frames,
                    resolution: settings.resolution,
                    hemisphere: true,
                    roughness,
                    occlusion: layer.leaf.map_or(0.0, |leaf| leaf.occlusion),
                };
                let jobbed = baking.and_then(|((jobs, root), mesh)| {
                    crate::impostors::bake_model_on(
                        world,
                        &root.join(&mesh),
                        wanted,
                        jobs.device,
                        jobs.verify,
                    )
                    .map_err(|error| {
                        ackee_core::log::warn!(%error, %mesh, "a foliage impostor could not be baked through the tool jobs; the renderer bakes it");
                    })
                    .ok()
                });
                let handle = jobbed.or_else(|| {
                    world.resource_mut::<Renderer>().map(|renderer| {
                        renderer.bake_impostor(&[(last.mesh, last.material)], wanted)
                    })
                });
                handle.map(|handle| {
                    foliage.impostors.push(handle);
                    FoliageImpostor {
                        impostor: handle,
                        distance: settings.distance,
                        fade: settings.fade,
                    }
                })
            }
            _ => None,
        };
        // Its first level as a cluster DAG, where the layer asks to be drawn as one and the
        // device can (Phase 86d).
        let virtual_geometry = match layer.virtual_geometry {
            true => layer
                .lods
                .first()
                .and_then(|lod| crate::game::virtual_model(world, asset_root, &lod.mesh)),
            false => None,
        };
        foliage.render_layers.push(Some(desc.layers.len()));
        desc.layers.push(FoliageLayerDesc {
            lods,
            cull_distance: layer.cull_distance,
            shadows: layer.shadows,
            wind_strength: layer.wind.strength,
            wind_frequency: layer.wind.frequency,
            impostor,
            virtual_geometry,
            leaf: layer
                .leaf
                .map(|leaf| FoliageLeaf {
                    translucency: leaf.translucency,
                    occlusion: leaf.occlusion,
                    variation: leaf.variation,
                    ground: leaf.ground,
                })
                .unwrap_or_default(),
        });
    }
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return;
    };
    let handle = renderer.create_foliage(&desc);
    let _ = world.insert(entity, FoliageRenderer { foliage: handle });
}

/// The patch of a tile's standing trees, and that of its felled ones.
const STANDING: (u32, u32) = (0, 0);
const FELLED: (u32, u32) = (0, 1);

/// A patch's key: grass (0) or trees (1), the layer, the tile and the patch in it.
fn patch_key(trees: bool, layer: usize, tile: (u32, u32), patch: (u32, u32)) -> u64 {
    (u64::from(trees) << 48)
        | ((layer as u64 & 0xff) << 40)
        | (u64::from(tile.0) << 28)
        | (u64::from(tile.1) << 16)
        | (u64::from(patch.0) << 8)
        | u64::from(patch.1)
}

fn key_tile(key: u64) -> (u32, u32) {
    (((key >> 28) & 0xfff) as u32, ((key >> 16) & 0xfff) as u32)
}

/// The horizontal distance from a point to a square, in the terrain's space.
fn square_distance(min: [f32; 2], size: f32, point: Vec3) -> f32 {
    let dx = (min[0] - point.x).max(point.x - (min[0] + size)).max(0.0);
    let dz = (min[1] - point.z).max(point.z - (min[1] + size)).max(0.0);
    (dx * dx + dz * dz).sqrt()
}

/// Gives the renderer the frame's wind: what foliage, swaying materials and wind-following
/// particles all bend and drift by.
///
/// The [`Wind`](crate::simulation::Wind) resource is the world's one wind, in meters a second;
/// its horizontal part is the direction and its length the speed. A world where nothing has
/// set a wind -- no weather, no script -- is fed
/// [`WindFrame::default`](ackee_render::WindFrame::default)'s direction and speed rather than
/// still air, because still air would stop the grass of every scene written before there was
/// weather. Setting the wind to anything, including zero, takes that default away, which is
/// what a scene asking for a calm day means.
///
/// The time always advances, wind or no wind: it is what the sway is sampled at, and a banner
/// in a scene that never mentions weather should still move in the wind the renderer's default
/// stands for.
pub fn feed_wind(world: &mut World, seconds: f32) {
    let blowing = world.resource::<crate::simulation::Wind>().copied();
    let gust = gust_of(world);
    world.resource_scope::<Renderer, _>(|_, renderer| {
        let calm = ackee_render::WindFrame::default();
        let (direction, speed) = match blowing {
            Some(wind) => {
                let horizontal = Vec3::new(wind.0.x, 0.0, wind.0.z);
                (
                    // A wind blowing straight down turns nothing; keep the direction the
                    // renderer had and let the speed say there is no wind.
                    horizontal.normalize_or(renderer.wind().direction),
                    horizontal.length(),
                )
            }
            None => (calm.direction, calm.speed),
        };
        renderer.set_wind(ackee_render::WindFrame {
            direction,
            speed,
            gust,
            seconds,
        });
    });
}

/// The renderer's field for what the weather says is falling.
pub fn render_kind(kind: crate::weather::PrecipitationKind) -> ackee_render::PrecipitationKind {
    use crate::weather::PrecipitationKind as Falling;
    use ackee_render::PrecipitationKind as Field;
    match kind {
        Falling::Rain | Falling::Auto => Field::Rain,
        Falling::Snow => Field::Snow,
        Falling::Sleet => Field::Sleet,
        Falling::Hail => Field::Hail,
        Falling::Dust => Field::Dust,
        Falling::Ash => Field::Ash,
    }
}

/// Gives the renderer what is falling: rain, snow, sleet, hail, dust, ash, or nothing at all.
///
/// The weather owns it -- there is no setting for precipitation on a scene or an environment --
/// so a world with no [`Weather`](crate::weather::Weather) in it, or one whose precipitation
/// has faded to nothing, is fed `None`, which is the renderer's whole feature switched off and
/// the frame it drew before there was weather.
///
/// The field is placed from the weather's own fixed tick and seed rather than from the clock,
/// which is what makes a replay of a storm the same storm: the same tick puts every drop back
/// where it was.
pub fn feed_precipitation(world: &mut World) {
    let falling = world
        .resource::<crate::weather::Weather>()
        .and_then(|weather| {
            let intensity = weather.precipitation_intensity();
            (intensity > 0.0).then(|| ackee_render::PrecipitationFrame {
                // What falls where the camera is (Phase 53): the region's kind at the region's
                // temperature, so walking up into a cold volume turns the rain to snow around
                // the player. Each kind is its own field (53c): sleet, hail, dust and ash have
                // their own particles, and hail bounces.
                kind: render_kind(weather.falling_kind()),
                intensity,
                // The same vector the grass leans in and the smoke drifts on, gust and all: rain
                // that fell straight down through a gale would look like a mistake.
                wind: weather.wind_vector(),
                gust: 0.0,
                tick: weather.tick(),
                seed: weather.seed(),
            })
        });
    let gust = gust_of(world);
    world.resource_scope::<Renderer, _>(|_, renderer| {
        renderer.set_precipitation(
            falling.map(|frame| ackee_render::PrecipitationFrame { gust, ..frame }),
        );
    });
}

/// Gives the renderer the cloud deck overhead: what the scene says it is made of, and how much
/// of it the weather has put there today.
///
/// Two halves that arrive together. The scene's `volumetric_clouds` section says how high the
/// deck is, how dense, how fine its billows and how fast it travels; the
/// [`Weather`](crate::weather::Weather) says how much of the sky is covered, how hard it is
/// raining through it, what wind is carrying it and whether a bolt is lighting it from inside.
/// A scene with no section, or a world with no weather, or a coverage that has faded to
/// nothing, is fed `None` -- which is the renderer's whole feature switched off and the frame
/// it drew before there were clouds.
///
/// The deck is placed from the weather's own fixed tick, as the precipitation is: the same
/// tick puts every billow back where it was, so a replay of a sky is the sky it recorded.
pub fn feed_clouds(world: &mut World, camera: Vec3) {
    let Some(desc) = world
        .resource::<crate::game::SceneEnvironment>()
        .and_then(|environment| environment.0.volumetric_clouds)
    else {
        world.resource_scope::<Renderer, _>(|_, renderer| renderer.set_clouds(None));
        return;
    };
    let overhead = world
        .resource::<crate::weather::Weather>()
        .and_then(|weather| {
            let coverage = weather.cloud_cover();
            // The cloud type (Phase 53g) shapes the deck where the weather map sets one; a
            // scene whose weather is the same everywhere keeps its deck as written.
            let (bottom, top, detail) = match weather.local() {
                Some(local) => ackee_scene::weather_map::deck_for_type(
                    desc.bottom,
                    desc.top,
                    desc.detail,
                    local.cloud_type,
                    weather
                        .sky_events()
                        .map_or(11_000.0, |s| s.cumulonimbus_top),
                ),
                None => (desc.bottom, desc.top, desc.detail),
            };
            (coverage > 0.0).then(|| ackee_render::CloudsFrame {
                settings: ackee_render::CloudSettings {
                    bottom,
                    top,
                    density: desc.density,
                    detail,
                    billow: desc.billow,
                    wind_scale: desc.wind_scale,
                    shadow: desc.shadow,
                    fly_through: desc.fly_through,
                },
                coverage,
                precipitation: weather.precipitation_intensity(),
                // The same vector the grass leans in and the rain falls through, so the deck
                // travels the way the weather under it says it is travelling.
                wind: weather.wind_vector(),
                // The weather's own clock and not the wall's: the scroll is `seconds * wind`,
                // and a scroll taken from the frame time would not repeat in a replay.
                seconds: weather.tick() as f32 * ackee_render::precipitation::TICK_SECONDS as f32,
                flash: weather
                    .flash()
                    .map(|flash| (flash_position(&desc, camera, flash), flash.strength)),
                seed: weather.seed(),
                tick: weather.tick(),
            })
        });
    world.resource_scope::<Renderer, _>(|_, renderer| renderer.set_clouds(overhead));
}

/// Where in the deck a flash is lighting from.
///
/// [`Flash`](crate::weather::Flash) publishes a *direction* rather than a place, because what
/// it was built for is turning the sun towards the bolt. The cloud march wants a point inside
/// the deck, so the direction is followed out to the middle of the slab, which is where the
/// light in a real strike comes from -- the bolt below the base is a line, and what a player
/// sees is the cloud it came out of lighting up.
fn flash_position(
    desc: &ackee_scene::format::VolumetricCloudsDesc,
    camera: Vec3,
    flash: crate::weather::Flash,
) -> Vec3 {
    let middle = (desc.bottom + desc.top) * 0.5;
    let direction = flash.direction.normalize_or(Vec3::Y);
    // Out along the direction until it reaches the middle of the slab. A bolt near the horizon
    // is a long way off and lights the deck over there; one overhead lights the deck overhead,
    // and the floor on the divisor is what keeps a bolt at the horizon from being placed a
    // hundred kilometres away.
    let reach = (middle - camera.y) / direction.y.max(0.15);
    camera + direction * reach.max(0.0)
}

/// Gives the renderer a picture of the surface state around the camera: how wet the ground is,
/// how deep the snow lies on it, what has walked through that snow and where the water pools.
///
/// The state is the [`SurfaceGrid`](crate::surface::SurfaceGrid)'s, and it stays there: this
/// packs a window of it into one image and hands it over. A world with no grid in it -- which
/// is every world with no weather, because the grid is inserted with the weather -- feeds
/// `None`, and a frame drawn with `None` is byte for byte the frame the same scene drew before
/// there was any surface state.
///
/// Packed every [`SURFACE_UPLOAD_PERIOD`](ackee_render::SURFACE_UPLOAD_PERIOD) frames in which
/// the state has changed, and whenever the window has moved by a texel since the last pack. A quarter of a megabyte of
/// texels is not free to fill in and not free to upload, and in four frames at sixty a second
/// a walking camera has moved the window by a third of a cell. Between packs the renderer
/// keeps the last image, which is what it would have uploaded anyway: the version the frame
/// carries is the grid's own hash, and an unchanged hash uploads nothing.
pub fn feed_surface_state(world: &mut World, camera: Vec3) {
    let Some(grid) = world.resource::<crate::surface::SurfaceGrid>() else {
        // Nothing to send, and the renderer has to be told so: a grid that was there last
        // frame and is not now must not leave a wet street behind it.
        world.resource_scope::<Renderer, _>(|_, renderer| renderer.set_surface_state(None));
        world.remove_resource::<SurfaceFeed>();
        return;
    };
    let extent = grid.extent();
    let resolution = ackee_render::SURFACE_RESOLUTION;
    let texel = extent / resolution as f32;
    // The window is snapped to whole texels, so that it slides under the shading rather than
    // swimming: a patch of ground stays in the texel it was in until the camera has moved a
    // whole one.
    let snapped = Vec3::new(
        (camera.x / texel).floor() * texel,
        camera.y,
        (camera.z / texel).floor() * texel,
    );
    let due = match world.resource::<SurfaceFeed>() {
        Some(feed) => {
            (feed.frame % ackee_render::SURFACE_UPLOAD_PERIOD == 0 && feed.state != grid.version())
                || feed.centre != [snapped.x, snapped.z]
        }
        None => true,
    };
    if due {
        let (image, exposure) = grid.pack_with_exposure(snapped, extent, resolution);
        // What lets the renderer skip an upload of an image it already holds: the last pack's
        // version where the picture is byte for byte the last one (settled weather, a still
        // camera), the grid's own otherwise. It was the grid's hash, an FNV over up to a
        // megabyte of planes every pack; this compares the 320 KB just packed instead, so a
        // still scene in settled weather still uploads nothing.
        let version = match world.resource::<SurfaceFeed>() {
            Some(last) if last.image == image && last.exposure == exposure => last.version,
            _ => grid.version(),
        };
        world.insert_resource(SurfaceFeed {
            frame: 0,
            centre: [snapped.x, snapped.z],
            state: grid.version(),
            version,
            image,
            exposure,
        });
    }
    // Out of the world and back, because the renderer comes out of it too and the image it is
    // given is borrowed from this.
    let Some(mut feed) = world.remove_resource::<SurfaceFeed>() else {
        return;
    };
    world.resource_scope::<Renderer, _>(|_, renderer| {
        renderer.set_surface_state(Some(ackee_render::SurfaceStateFrame {
            origin: feed.image.origin,
            cell_size: feed.image.cell_size,
            resolution: feed.image.resolution,
            rgba: &feed.image.rgba,
            exposure: &feed.exposure,
            detail: &feed.image.detail,
            deep: &feed.image.deep,
            version: feed.version,
        }));
    });
    feed.frame = feed.frame.wrapping_add(1);
    world.insert_resource(feed);
}

/// The last window packed for the renderer, kept so that the frames between packs send it
/// again rather than building it again.
struct SurfaceFeed {
    /// Frames since the last pack, counted up to [`ackee_render::SURFACE_UPLOAD_PERIOD`].
    frame: u64,
    /// The snapped centre the window was packed around.
    centre: [f32; 2],
    /// The grid's version the window was packed from, the same while there is nothing new in it.
    state: u64,
    /// The grid's version when it was packed, which is what tells the renderer whether to
    /// upload.
    version: u64,
    image: crate::surface::SurfaceImage,
    /// The baked sky exposure over the same square, one byte a texel.
    exposure: Vec<u8>,
}

/// How hard the wind is gusting right now, as a fraction of the steady wind, 0 to 1.
///
/// The [`Wind`](crate::simulation::Wind) resource is one vector and already has the gust in its
/// length, which is what carries a gust through hair, cloth and particles. Foliage and swaying
/// materials want to know how much of that length is gust, because a gust bends them further
/// than the same steady wind would -- so it is read from the weather itself, the one place that
/// knows. A world with no weather never gusts.
fn gust_of(world: &World) -> f32 {
    let Some(weather) = world.resource::<crate::weather::Weather>() else {
        return 0.0;
    };
    let steady = weather.wind_speed();
    match steady > 1e-3 {
        true => (weather.gust() / steady).clamp(0.0, 1.0),
        false => 0.0,
    }
}

/// Grows foliage around cameras (see the module docs).
pub fn update_terrain_foliage(world: &mut World) {
    update_terrain_foliage_with_views(world, &[]);
}

/// [`update_terrain_foliage`] with extra views (the editor's scene camera).
pub fn update_terrain_foliage_with_views(world: &mut World, views: &[Vec3]) {
    if ackee_render::is_headless(world) {
        return;
    }
    let seconds = world
        .resource::<ackee_core::time::Time>()
        .map_or(0.0, |time| time.elapsed_secs());
    feed_wind(world, seconds);
    // The wind round the camera as a 3D texture, on the Full tier (Phase 53d).
    crate::wind_volume::feed_wind_volume(world);
    feed_precipitation(world);
    let mut view_positions: Vec<Vec3> = views.to_vec();
    view_positions.extend(
        streaming_sources(world)
            .iter()
            .filter(|source| source.view)
            .map(|source| source.position),
    );
    // The surface state and the clouds follow the first view, which is the editor's camera
    // where there is one and the player's otherwise -- the same view the foliage grows around.
    let view = view_positions.first().copied().unwrap_or(Vec3::ZERO);
    feed_surface_state(world, view);
    feed_clouds(world, view);
    let terrains: Vec<(Entity, Vec3, ackee_core::Handle<ackee_render::GpuFoliage>)> = world
        .query_ref::<(Entity, &TerrainFoliage, &FoliageRenderer)>()
        .filter_map(|(entity, _, renderer)| {
            Some((
                entity,
                world_transform(world, entity)?.translation,
                renderer.foliage,
            ))
        })
        .collect();
    for (entity, origin, handle) in terrains {
        let Some(mut foliage) = world.remove::<TerrainFoliage>(entity) else {
            continue;
        };
        world.resource_scope::<Renderer, _>(|world, renderer| {
            renderer.set_foliage_wind(handle, seconds);
            if let (Some(stream), Some(terrain)) = (
                world.get::<TerrainStream>(entity),
                world.get::<Terrain>(entity),
            ) {
                let layout = terrain.layout(stream.0.manifest());
                let views: Vec<Vec3> = view_positions.iter().map(|v| *v - origin).collect();
                grow(
                    renderer,
                    handle,
                    &mut foliage,
                    world.get::<TerrainTrees>(entity),
                    &stream.0,
                    (&layout, origin),
                    &views,
                );
            }
        });
        let _ = world.insert(entity, foliage);
    }
}

/// Drops every terrain's foliage patches, so they grow again where the world now is (a
/// floating origin's rebase, Phase 55c: a patch's instances are world-space). How many.
pub fn regrow_everywhere(world: &mut World) -> usize {
    let terrains: Vec<(Entity, Vec<(u32, u32)>)> = world
        .query_ref::<(Entity, &TerrainFoliage)>()
        .map(|(entity, foliage)| {
            let mut tiles: Vec<(u32, u32)> =
                foliage.uploaded.iter().map(|key| key_tile(*key)).collect();
            tiles.sort_unstable();
            tiles.dedup();
            (entity, tiles)
        })
        .collect();
    terrains
        .into_iter()
        .map(|(entity, tiles)| regrow_tiles(world, entity, &tiles))
        .sum()
}

/// Drops a terrain's foliage patches on these tiles, so they grow again from the tiles' current
/// data (after an editor changes them). Returns how many patches were dropped.
pub fn regrow_tiles(world: &mut World, entity: Entity, tiles: &[(u32, u32)]) -> usize {
    let Some(handle) = world.get::<FoliageRenderer>(entity).map(|r| r.foliage) else {
        return 0;
    };
    let Some(mut foliage) = world.remove::<TerrainFoliage>(entity) else {
        return 0;
    };
    let stale: Vec<u64> = foliage
        .uploaded
        .iter()
        .copied()
        .filter(|key| tiles.contains(&key_tile(*key)))
        .collect();
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        for &key in &stale {
            renderer.remove_foliage_patch(handle, key);
        }
    }
    for key in &stale {
        foliage.uploaded.remove(key);
        foliage.revisions.remove(key);
        foliage.moving.remove(key);
    }
    let _ = world.insert(entity, foliage);
    stale.len()
}

fn grow(
    renderer: &mut Renderer,
    handle: ackee_core::Handle<ackee_render::GpuFoliage>,
    foliage: &mut TerrainFoliage,
    trees: Option<&TerrainTrees>,
    stream: &ackee_terrain::TerrainStreamer,
    (layout, origin): (&TerrainLayout, Vec3),
    views: &[Vec3],
) {
    let nearest = |min: [f32; 2], size: f32| {
        views
            .iter()
            .map(|&view| square_distance(min, size, view))
            .fold(f32::INFINITY, f32::min)
    };
    let loaded = stream.loaded_tiles();
    let cell = layout.cell_size();
    let patches_per_side = CELL_RESOLUTION.div_ceil(PATCH_CELLS);
    let mut wanted: Vec<(f32, u64)> = Vec::new();
    let mut keep: HashSet<u64> = HashSet::new();
    let grass_count = foliage.grass.len();
    for (index, (layer, _)) in foliage.grass.iter().enumerate() {
        if foliage
            .render_layers
            .get(index)
            .copied()
            .flatten()
            .is_none()
        {
            continue;
        }
        for &(tx, tz) in &loaded {
            let [min_x, min_z] = layout.tile_min(tx, tz);
            if nearest([min_x, min_z], layout.tile_size()) > layer.cull_distance + PATCH_HYSTERESIS
            {
                continue;
            }
            for pz in 0..patches_per_side {
                for px in 0..patches_per_side {
                    let size = PATCH_CELLS as f32 * cell;
                    let min = [
                        min_x + (px * PATCH_CELLS) as f32 * cell,
                        min_z + (pz * PATCH_CELLS) as f32 * cell,
                    ];
                    let distance = nearest(min, size);
                    let key = patch_key(false, index, (tx, tz), (px, pz));
                    if distance <= layer.cull_distance + PATCH_HYSTERESIS {
                        keep.insert(key);
                    }
                    if distance <= layer.cull_distance {
                        wanted.push((distance, key));
                    }
                }
            }
        }
    }
    for (index, layer) in foliage.trees.iter().enumerate() {
        let Some(layer) = layer else {
            continue;
        };
        if foliage
            .render_layers
            .get(grass_count + index)
            .copied()
            .flatten()
            .is_none()
        {
            continue;
        }
        for &(tx, tz) in &loaded {
            let distance = nearest(layout.tile_min(tx, tz), layout.tile_size());
            let felled = trees.is_some_and(|trees| trees.felled_in((tx, tz)) > 0);
            for patch in [STANDING, FELLED].into_iter().take(1 + usize::from(felled)) {
                let key = patch_key(true, index, (tx, tz), patch);
                if distance <= layer.cull_distance + PATCH_HYSTERESIS {
                    keep.insert(key);
                }
                if distance <= layer.cull_distance {
                    wanted.push((distance, key));
                }
            }
        }
    }
    // Drop what's out of reach or unloaded.
    let loaded_set: HashSet<(u32, u32)> = loaded.iter().copied().collect();
    let stale: Vec<u64> = foliage
        .uploaded
        .iter()
        .copied()
        .filter(|key| !keep.contains(key) || !loaded_set.contains(&key_tile(*key)))
        .collect();
    for key in stale {
        renderer.remove_foliage_patch(handle, key);
        foliage.uploaded.remove(&key);
        foliage.revisions.remove(&key);
        foliage.moving.remove(&key);
    }
    // Grow the nearest missing patches.
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut generated = 0;
    let mut instances: Vec<FoliageInstance> = Vec::new();
    for (_, key) in wanted {
        let of_trees = key >> 48 == 1;
        let tile = key_tile(key);
        let (revision, falling) = match trees.filter(|_| of_trees) {
            Some(trees) => (
                trees.revision(tile),
                key & 0xffff != 0 && trees.is_falling_in(tile),
            ),
            None => (0, false),
        };
        // Drawn again while one of its trees falls, and once more when the last has landed.
        let shown = foliage.uploaded.contains(&key)
            && foliage.revisions.get(&key).copied().unwrap_or(0) == revision
            && !falling
            && !foliage.moving.contains(&key);
        if shown {
            continue;
        }
        // A patch to grow waits its turn; one that has changed shows it now.
        if generated == MAX_PATCHES_PER_FRAME && !foliage.uploaded.contains(&key) {
            continue;
        }
        let index = ((key >> 40) & 0xff) as usize;
        let patch = (((key >> 8) & 0xff) as u32, (key & 0xff) as u32);
        let Some(tile_data) = stream.tile_data(tile.0, tile.1) else {
            continue;
        };
        instances.clear();
        let render_layer = if of_trees {
            let Some(layer) = foliage.trees[index].as_ref() else {
                continue;
            };
            let of_layer = |i: usize| usize::from(tile_data.trees()[i].layer) == index;
            let place = |id: TreeId| place_tree(layout, tile_data, tile, id.index, layer);
            if patch == STANDING {
                let standing = (0..tile_data.trees().len())
                    .filter(|&i| of_layer(i))
                    .map(|i| TreeId {
                        tile,
                        index: i as u32,
                    })
                    .filter(|&id| trees.is_none_or(|trees| trees.fall(id).is_none()));
                instances.extend(standing.filter_map(place));
            } else if let Some(trees) = trees {
                let query = TerrainQuery::new(*layout, stream);
                instances.extend(
                    trees
                        .felled_of(tile)
                        .filter(|(id, _)| {
                            (id.index as usize) < tile_data.trees().len()
                                && of_layer(id.index as usize)
                        })
                        .filter_map(|(id, fall)| {
                            Some(fallen_pose(&query, &place(id)?, layer, &fall))
                        }),
                );
            }
            foliage.render_layers[grass_count + index]
        } else {
            let (layer, splat) = &foliage.grass[index];
            scatter_grass(
                layout,
                tile_data,
                tile,
                patch,
                index,
                layer,
                *splat,
                &mut instances,
            );
            foliage.render_layers[index]
        };
        let Some(render_layer) = render_layer else {
            continue;
        };
        let world_instances: Vec<FoliageInstanceDesc> = instances
            .iter()
            .map(|instance| FoliageInstanceDesc {
                position: origin + instance.position,
                rotation: instance.rotation,
                scale: instance.scale,
            })
            .collect();
        renderer.set_foliage_patch(handle, key, render_layer, &world_instances);
        if foliage.uploaded.insert(key) {
            generated += 1;
        }
        if revision > 0 {
            foliage.revisions.insert(key, revision);
        }
        match falling {
            true => foliage.moving.insert(key),
            false => foliage.moving.remove(&key),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_keys_round_trip_their_tile() {
        let key = patch_key(true, 7, (63, 41), (15, 3));
        assert_eq!(key_tile(key), (63, 41));
        assert_eq!(key >> 48, 1);
        assert_eq!((key >> 40) & 0xff, 7);
        assert_ne!(key, patch_key(false, 7, (63, 41), (15, 3)));
        assert_eq!(
            square_distance([0.0, 0.0], 10.0, Vec3::new(13.0, 5.0, 14.0)),
            5.0
        );
    }
}
