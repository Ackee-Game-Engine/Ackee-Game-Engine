//! ABI 1.67 engine functions (ADR 0168): paint and decals. The engine paints them
//! (`ackee_engine::livery`); here is what there is to paint, with or without a renderer.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_abi_core::{OptOut, TextOut};
use ackee_assembly::livery::Picture;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::assembly::AssemblyFile;
use ackee_scene::livery::{LayerDesc, LayerShape, LayerWay, LiveryDesc, MAX_LAYERS, PaintDesc};
use ackee_script_api::*;
use ackee_vfs::pack::normalize_name;

use crate::api::HostState;
use crate::api_assembly::read;
use crate::from_abi_entity;

/// What an entity is painted with.
#[derive(Debug, Clone, PartialEq)]
pub struct Livery {
    pub desc: LiveryDesc,
    /// Goes up with each change.
    pub version: u64,
}

impl Component for Livery {}

/// The pictures that liveries were painted with, by file, `None` for one that is none (a resource of
/// the engine's).
#[derive(Debug, Default)]
pub struct LiveryPictures(pub HashMap<String, Option<Arc<Picture>>>);

/// Forgets what was read from files under a folder, as others take their place.
pub(crate) fn forget_files(world: &mut World, folder: &str) {
    if let Some(files) = world.resource_mut::<LiveryPictures>() {
        files.0.retain(|name, _| !name.starts_with(folder));
    }
}

fn put(world: &mut World, entity: Entity, desc: LiveryDesc) -> bool {
    let version = crate::api_assembly::next_version(world);
    world.insert(entity, Livery { desc, version }).is_ok()
}

/// Gives an entity the livery its scene says.
pub fn load_livery(world: &mut World, entity: Entity, desc: &LiveryDesc) -> bool {
    let desc = match desc.file.is_empty() {
        true => Some(desc.clone()).filter(|desc| desc.problem().is_none()),
        false => read::<LiveryDesc>(world, &desc.file),
    };
    desc.is_some_and(|desc| put(world, entity, desc))
}

/// The livery a scene says an entity has, as it is now.
pub fn save_livery(world: &World, entity: Entity) -> Option<LiveryDesc> {
    Some(world.get::<Livery>(entity)?.desc.clone())
}

fn livery(world: &World, entity: AckeeEntity) -> Option<&Livery> {
    world.get::<Livery>(from_abi_entity(entity))
}

/// Changes an entity's livery, which it is given where it has none.
fn change(
    world: &mut World,
    entity: AckeeEntity,
    to: impl FnOnce(&mut LiveryDesc) -> bool,
) -> bool {
    let mut desc = livery(world, entity).map_or_else(LiveryDesc::default, |l| l.desc.clone());
    to(&mut desc) && put(world, from_abi_entity(entity), desc)
}

pub(crate) fn livery_load(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    file: &str,
) -> bool {
    let desc = read::<LiveryDesc>(world, file);
    desc.is_some_and(|desc| put(world, from_abi_entity(entity), desc))
}

pub(crate) fn livery_set_paint(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    paint: AckeePaint,
) -> bool {
    let paint = PaintDesc {
        color: [paint.color.x, paint.color.y, paint.color.z],
        metallic: paint.metallic,
        roughness: paint.roughness,
        clearcoat: paint.clearcoat,
    };
    paint.is_sound()
        && change(world, entity, |desc| {
            desc.paint = paint;
            true
        })
}

pub(crate) fn livery_layer_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    layer: AckeeLiveryLayer,
    image: &str,
) -> bool {
    let way = match layer.way {
        ACKEE_LAYER_PROJECTED => LayerWay::Projected,
        ACKEE_LAYER_THROUGH => LayerWay::Through,
        ACKEE_LAYER_FLAT => LayerWay::Flat,
        _ => return false,
    };
    let c = layer.color;
    let new = LayerDesc {
        image: image.to_owned(),
        shape: if layer.disc != 0 {
            LayerShape::Disc
        } else {
            LayerShape::Box
        },
        way,
        color: [c.r, c.g, c.b, c.a],
        at: [layer.at.x, layer.at.y, layer.at.z],
        rotation: [layer.rotation.x, layer.rotation.y, layer.rotation.z],
        size: [layer.size.x, layer.size.y, layer.size.z],
    };
    let named = image.is_empty() || normalize_name(image).as_deref() == Some(image);
    new.is_sound()
        && named
        && change(world, entity, |desc| {
            let index = index as usize;
            if let Some(own) = desc.layers.get_mut(index) {
                *own = new;
                return true;
            }
            let next = index == desc.layers.len() && index < MAX_LAYERS;
            desc.layers.extend(next.then_some(new));
            next
        })
}

pub(crate) fn livery_layer(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    out: OptOut<'_, AckeeLiveryLayer>,
) -> bool {
    let Some(layer) = livery(world, entity).and_then(|l| l.desc.layers.get(index as usize)) else {
        return false;
    };
    let vec3 = |[x, y, z]: [f32; 3]| AckeeVec3 { x, y, z };
    let [r, g, b, a] = layer.color;
    out.set(AckeeLiveryLayer {
        at: vec3(layer.at),
        rotation: vec3(layer.rotation),
        size: vec3(layer.size),
        color: AckeeColor { r, g, b, a },
        way: match layer.way {
            LayerWay::Projected => ACKEE_LAYER_PROJECTED,
            LayerWay::Through => ACKEE_LAYER_THROUGH,
            LayerWay::Flat => ACKEE_LAYER_FLAT,
        },
        disc: u32::from(layer.shape == LayerShape::Disc),
    });
    true
}

pub(crate) fn livery_layer_image(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    (livery(world, entity))
        .and_then(|l| l.desc.layers.get(index as usize))
        .map_or(0, |layer| out.put(&layer.image))
}

pub(crate) fn livery_layer_remove(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
) -> bool {
    livery(world, entity).is_some_and(|l| (index as usize) < l.desc.layers.len())
        && change(world, entity, |desc| {
            desc.layers.remove(index as usize);
            true
        })
}

pub(crate) fn livery_layer_count(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> u32 {
    livery(world, entity).map_or(0, |l| l.desc.layers.len() as u32)
}

pub(crate) fn livery_export(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: TextOut<'_>,
) -> usize {
    livery(world, entity).map_or(0, |l| out.put(&crate::api_assembly::written(&l.desc)))
}

pub(crate) fn livery_import(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    text: &str,
) -> bool {
    match LiveryDesc::parse(text, std::path::Path::new("an import")) {
        Ok(desc) if desc.file.is_empty() => put(world, from_abi_entity(entity), desc),
        Ok(_) => false,
        Err(error) => {
            ackee_core::log::warn!(%error, "a livery is not taken");
            false
        }
    }
}

pub(crate) fn livery_remove(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> bool {
    world.remove::<Livery>(from_abi_entity(entity)).is_some()
}
