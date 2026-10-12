//! 2D in a game (Phase 58): a scene's tilemaps, 2D physics, 2D lights, nine-slices and 2D
//! skeletons, from their scene sections to what the renderer and physics see.
//!
//! - A tilemap entity keeps its map and tile set ([`Tilemap2d`]) and is drawn by its
//!   [`TilemapRender`]: when its tiles change, only the chunks that changed are drawn again
//!   (its [`TilemapDrawCache`] keeps what each chunk was drawn from), and when an animated
//!   tile turns a frame, only the quads that show it change. Its collision layers' solid
//!   tiles become one set of chains: 2D physics' static colliders and 2D lights' occluders.
//! - `environment.physics_2d` gives the scene a [`Physics2d`], stepped on the fixed tick
//!   after gameplay's frameworks, the same way 3D physics is.
//! - `environment.ambient_2d` lights sprites with [`Light2d`]s.
//! - A 2D skeleton spawns a sprite per slot as children and poses them every frame.

use std::path::Path;

use ackee_2d::skeleton::Skeleton;
use ackee_2d::tileset::TileSet;
use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity, World};
pub use ackee_physics2d::{Character2d, Collider2d, Joint2d, Layers2d, Physics2d, RigidBody2d};
use ackee_render::GpuTexture;
use ackee_render::Sprite;
pub use ackee_render::two_d::{
    Ambient2d, Light2d, NineSliceSprite, Occluder2d, Redraw, Skeleton2d, TileChunkRender,
    TileLayerRender, TileQuad, Tilemap2d, TilemapDrawCache, TilemapRender, affine_transform,
    pose_skeleton,
};
use ackee_scene::Transform;
use ackee_scene::format::{EntityDesc, EnvironmentDesc};
use ackee_scene::hierarchy::world_transform;

/// Reads a tile set and its sheet's size, beside an asset root.
fn load_tileset(asset_root: &Path, file: &str) -> Result<(TileSet, std::path::PathBuf), String> {
    let path = asset_root.join(file);
    let text = ackee_vfs::read_to_string(&path).map_err(|e| format!("`{file}`: {e}"))?;
    let set = TileSet::parse(&text).map_err(|e| format!("`{file}`: {e}"))?;
    let sheet = path.parent().unwrap_or(asset_root).join(&set.sheet);
    Ok((set, sheet))
}

/// Applies the scene-wide 2D settings: a [`Physics2d`] for a scene that asks for one (with
/// the project's collision layers), and the ambient that turns 2D lighting on.
pub fn apply_environment(world: &mut World, environment: &EnvironmentDesc) {
    match environment.physics_2d {
        Some(settings) => {
            let mut physics = Physics2d::new(settings);
            if let Some(layers) = world
                .resource::<ackee_physics::Physics>()
                .map(|p| p.collision_layers().clone())
                && let Ok(layers) = Layers2d::new(layers.names(), &layers.ignored_pairs())
            {
                physics.set_layers(layers);
            }
            world.insert_resource(physics);
        }
        None => {
            world.remove_resource::<Physics2d>();
        }
    }
    match environment.ambient_2d {
        Some(ambient) => {
            world.insert_resource(Ambient2d(ambient));
        }
        None => {
            world.remove_resource::<Ambient2d>();
        }
    }
}

/// Spawns an entity's 2D sections.
pub fn spawn_sections(
    world: &mut World,
    entity: Entity,
    desc: &EntityDesc,
    asset_root: &Path,
    load_texture: &mut dyn FnMut(&mut World, &Path) -> Option<Handle<GpuTexture>>,
) {
    if let Some(map) = &desc.tilemap {
        match load_tileset(asset_root, &map.tileset) {
            Ok((set, sheet_path)) => {
                if let Err(error) = map.validate(&set) {
                    ackee_core::log::error!(%error, entity = ?desc.name, "tilemap does not match its tile set");
                }
                let sheet = ackee_asset::load_image(&sheet_path)
                    .map(|image| [image.width, image.height])
                    .unwrap_or([1, 1]);
                let texture = load_texture(world, &sheet_path);
                let state = Tilemap2d::new(map.clone(), set, sheet, texture);
                let _ = world.insert(entity, state.render(0.0));
                let _ = world.insert(entity, state);
            }
            Err(error) => ackee_core::log::error!(%error, "tilemap not loaded"),
        }
    }
    if let Some(physics) = &desc.physics_2d {
        if let Some(body) = physics.body {
            let _ = world.insert(entity, RigidBody2d(body));
        }
        if let Some(collider) = &physics.collider {
            let _ = world.insert(entity, Collider2d(collider.clone()));
        }
        if let Some(joint) = &physics.joint {
            // `joint.other` is a scene id: the step finds the entity once it exists.
            let _ = world.insert(
                entity,
                Joint2d {
                    desc: joint.clone(),
                    other: None,
                },
            );
        }
        if let Some(character) = physics.character {
            let _ = world.insert(
                entity,
                Character2d {
                    desc: character,
                    grounded: false,
                },
            );
        }
    }
    if let Some(canvas) = desc.world_canvas {
        let _ = world.insert(
            entity,
            ackee_scene::ui::WorldCanvas {
                size: canvas.size,
                units: canvas.units,
                billboard: canvas.billboard,
                depth_test: canvas.depth_test,
                commands: Vec::new(),
            },
        );
    }
    if let Some(light) = desc.light_2d {
        let _ = world.insert(
            entity,
            Light2d {
                color: light.color,
                intensity: light.intensity,
                radius: light.radius,
                shadows: light.shadows,
            },
        );
    }
    if let (Some(sprite), Some(borders)) = (
        &desc.sprite,
        desc.sprite.as_ref().and_then(|s| s.nine_slice),
    ) {
        let texels = sprite
            .texture
            .as_ref()
            .and_then(|file| ackee_asset::load_image(asset_root.join(file)).ok())
            .map_or([1.0, 1.0], |image| {
                [
                    image.width as f32 / sprite.sheet[0].max(1) as f32,
                    image.height as f32 / sprite.sheet[1].max(1) as f32,
                ]
            });
        let _ = world.insert(
            entity,
            NineSliceSprite {
                slice: ackee_2d::nine_slice::NineSlice { borders },
                texels,
                // A border texel is as wide in the world as a texel of the sprite's own size.
                units_per_texel: sprite.size[0] / texels[0].max(1.0),
            },
        );
    }
    if let Some(desc2d) = &desc.skeleton_2d {
        let loaded = ackee_vfs::read_to_string(asset_root.join(&desc2d.file))
            .map_err(|e| e.to_string())
            .and_then(|json| Skeleton::from_dragonbones(&json));
        match loaded {
            Ok(skeleton) => {
                let scale = 1.0 / desc2d.pixels_per_unit.max(1e-3);
                let mut slots = Vec::new();
                for (i, slot) in skeleton.slots.iter().enumerate() {
                    let texture = slot.image.as_ref().and_then(|image| {
                        load_texture(
                            world,
                            &asset_root.join(&desc2d.images).join(format!("{image}.png")),
                        )
                    });
                    let size = slot
                        .image
                        .as_ref()
                        .and_then(|image| {
                            ackee_asset::load_image(
                                asset_root.join(&desc2d.images).join(format!("{image}.png")),
                            )
                            .ok()
                        })
                        .map_or([1.0, 1.0], |image| {
                            [image.width as f32 * scale, image.height as f32 * scale]
                        });
                    let child = world.spawn_bundle((
                        Transform::default(),
                        Sprite {
                            texture,
                            size,
                            layer: desc2d.layer + i as i32,
                            ..Default::default()
                        },
                    ));
                    let _ = ackee_scene::hierarchy::set_parent(world, child, Some(entity), false);
                    slots.push(child);
                }
                let mut state = Skeleton2d {
                    skeleton,
                    clip: None,
                    seconds: 0.0,
                    speed: 1.0,
                    slots,
                    scale,
                };
                if let Some(clip) = &desc2d.clip
                    && !state.play(clip)
                {
                    ackee_core::log::warn!(clip = %clip, "unknown 2D skeleton clip");
                }
                pose_skeleton(world, &state);
                let _ = world.insert(entity, state);
            }
            Err(error) => {
                ackee_core::log::error!(%error, file = %desc2d.file, "2D skeleton not loaded")
            }
        }
    }
}

/// Every frame: tilemaps whose tiles changed or whose animated tiles turned are drawn again,
/// only as much as changed ([`Tilemap2d::redraw`]), and skeletons advance and pose their
/// sprites.
pub fn update_2d(world: &mut World) {
    let seconds = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, |t| t.elapsed().as_secs_f64());
    let dt = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, |t| t.delta_secs());
    let maps: Vec<Entity> = world
        .query_ref::<(Entity, &Tilemap2d)>()
        .map(|(e, _)| e)
        .collect();
    for entity in maps {
        let Some(state) = world.get::<Tilemap2d>(entity) else {
            continue;
        };
        let drawn = world.get::<TilemapRender>(entity).is_some();
        if drawn && !state.changed() && state.frames_at(seconds) == state.shown {
            continue;
        }
        // The drawing and its cache come out of the entity while the map brings them up to
        // date; a map without a drawing starts from nothing.
        let mut render = world
            .get_mut::<TilemapRender>(entity)
            .map(std::mem::take)
            .unwrap_or_default();
        let mut cache = match drawn {
            true => world
                .get_mut::<TilemapDrawCache>(entity)
                .map(std::mem::take)
                .unwrap_or_default(),
            false => TilemapDrawCache::default(),
        };
        let Some(state) = world.get_mut::<Tilemap2d>(entity) else {
            continue;
        };
        let done = state.redraw(&mut render, &mut cache, seconds);
        let outlines = done.tiles_changed.then(|| state.outlines());
        let _ = world.insert(entity, render);
        let _ = world.insert(entity, cache);
        if let Some(outlines) = outlines {
            let segments = ackee_2d::light::segments_of(&outlines);
            let _ = world.insert(entity, Occluder2d { segments });
            let _ = world.insert(entity, TilemapChains(outlines));
        }
    }
    let skeletons: Vec<Entity> = world
        .query_ref::<(Entity, &Skeleton2d)>()
        .map(|(e, _)| e)
        .collect();
    for entity in skeletons {
        let Some(state) = world.get_mut::<Skeleton2d>(entity) else {
            continue;
        };
        state.seconds += dt * state.speed;
        let state = state.clone();
        pose_skeleton(world, &state);
    }
}

/// A tilemap's collision outline in its own space, waiting for 2D physics to take it.
#[derive(Debug, Clone, PartialEq)]
pub struct TilemapChains(pub Vec<Vec<[f32; 2]>>);

impl Component for TilemapChains {}

/// One fixed tick of 2D physics: tilemap outlines that changed become static chains (placed
/// by their entities' transforms), joints find their other entities, and the world steps.
pub fn step_physics_2d(world: &mut World) {
    if world.resource::<Physics2d>().is_none() {
        return;
    }
    ackee_core::profile_scope!("physics 2d");
    let step = world
        .resource::<ackee_core::FixedTime>()
        .map_or(1.0 / 60.0, |t| t.step_secs());
    let fresh: Vec<(Entity, Vec<Vec<[f32; 2]>>)> = world
        .query_ref::<(Entity, &TilemapChains)>()
        .map(|(e, c)| (e, c.0.clone()))
        .collect();
    for (entity, chains) in fresh {
        let matrix = world_transform(world, entity).map_or(Mat4::IDENTITY, |t| t.matrix());
        let placed: Vec<Vec<[f32; 2]>> = chains
            .iter()
            .map(|chain| {
                chain
                    .iter()
                    .map(|p| {
                        let at = matrix.transform_point3(Vec3::new(p[0], p[1], 0.0));
                        [at.x, at.y]
                    })
                    .collect()
            })
            .collect();
        if let Some(physics) = world.resource_mut::<Physics2d>() {
            physics.set_static_chains(entity, &placed);
        }
        world.remove::<TilemapChains>(entity);
    }
    let pending: Vec<(Entity, u64)> = world
        .query_ref::<(Entity, &Joint2d)>()
        .filter(|(_, j)| j.other.is_none())
        .filter_map(|(e, j)| Some((e, j.desc.other?)))
        .collect();
    for (entity, id) in pending {
        let other = world
            .resource::<ackee_scene::ids::EntityMap>()
            .and_then(|map| map.entity(world, id));
        if let (Some(other), Some(joint)) = (other, world.get_mut::<Joint2d>(entity)) {
            joint.other = Some(other);
        }
    }
    world.resource_scope::<Physics2d, _>(|world, physics| physics.step(world, step));
}
