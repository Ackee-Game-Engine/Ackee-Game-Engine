//! Liveries (ABI 1.67, ADR 0168): an entity with one is drawn in materials of its own, whose colour
//! is a picture painted for its mesh.
//!
//! A material that is a graph's keeps what its graph says, and a level of detail with a material of
//! its own keeps that.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_assembly::livery::{Picture, Skin, bake};
use ackee_asset::ImageData;
use ackee_core::Handle;
use ackee_ecs::{Component, Entity, World};
use ackee_render::{
    GpuTexture, Material, MaterialDesc, MeshImpostor, MeshRenderer, Renderer, SkinnedMeshRenderer,
    TextureOptions,
};
use ackee_scene::livery::LiveryDesc;
use ackee_script_host::{Livery, LiveryPictures};

use crate::entity_materials::{slots, swap_slot};
use crate::game::GameAssets;

/// What an entity was given to wear its livery.
#[derive(Debug)]
struct Worn {
    version: u64,
    size: u32,
    picture: Handle<GpuTexture>,
    /// (its shared one, its own) for each material that is painted.
    swaps: Vec<(Handle<Material>, Handle<Material>)>,
}

impl Component for Worn {}

/// Paints what has changed.
pub(crate) fn update(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    let mut stale: Vec<Entity> = (world.query_ref::<(Entity, &Worn)>())
        .filter(|(entity, _)| !world.has::<Livery>(*entity))
        .map(|(entity, _)| entity)
        .collect();
    stale.sort_unstable_by_key(|entity| entity.to_bits());
    for entity in stale {
        release(world, entity);
    }
    let mut changed: Vec<(Entity, u64, LiveryDesc)> = (world.query_ref::<(Entity, &Livery)>())
        .filter(|(entity, own)| world.get::<Worn>(*entity).map(|w| w.version) != Some(own.version))
        // One whose mesh is not there yet waits for it.
        .filter(|(entity, _)| {
            world.has::<MeshRenderer>(*entity) || world.has::<SkinnedMeshRenderer>(*entity)
        })
        .map(|(entity, own)| (entity, own.version, own.desc.clone()))
        .collect();
    changed.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    for (entity, version, desc) in changed {
        ackee_core::profile_scope!("livery::paint");
        paint(world, entity, version, &desc);
    }
}

/// The pictures of a livery's layers, each read once.
fn pictures(world: &mut World, desc: &LiveryDesc) -> HashMap<String, Arc<Picture>> {
    let Some(root) = world
        .resource::<GameAssets>()
        .map(|assets| assets.root.clone())
    else {
        return HashMap::new();
    };
    let mut all = world
        .remove_resource::<LiveryPictures>()
        .unwrap_or_default();
    let mut out = HashMap::new();
    for name in desc
        .layers
        .iter()
        .map(|l| &l.image)
        .filter(|n| !n.is_empty())
    {
        let own = all.0.entry(name.clone()).or_insert_with(|| {
            let image = ackee_asset::load_image(root.join(name))
                .map_err(|error| ackee_core::log::error!(%error, "a livery's picture is left out"))
                .ok()?;
            Picture::new(image.width, image.height, &image.rgba8).map(Arc::new)
        });
        if let Some(own) = own {
            out.insert(name.clone(), own.clone());
        }
    }
    world.insert_resource(all);
    out
}

fn paint(world: &mut World, entity: Entity, version: u64, desc: &LiveryDesc) {
    let meshes = crate::deform::whole_meshes(world, entity).unwrap_or_default();
    let painted = |slot: usize| desc.slots.is_empty() || desc.slots.contains(&(slot as u32));
    let skins: Vec<Skin<'_>> = (meshes.iter().enumerate())
        .filter(|(slot, _)| painted(*slot))
        .map(|(_, mesh)| Skin {
            positions: &mesh.positions,
            normals: &mesh.normals,
            uvs: &mesh.uvs,
            indices: &mesh.indices,
        })
        .collect();
    let pictures = pictures(world, desc);
    let image = ImageData {
        width: desc.size,
        height: desc.size,
        rgba8: bake(desc, &skins, &pictures),
    };

    let was = world.remove::<Worn>(entity);
    // The shared materials, whether it wears its own of them now or not.
    let shared: Vec<Handle<Material>> = (slots(world, entity).into_iter())
        .map(|now| {
            let of = was
                .iter()
                .flat_map(|was| &was.swaps)
                .find(|(_, own)| *own == now);
            of.map_or(now, |(shared, _)| *shared)
        })
        .collect();
    let renderer = world.resource_mut::<Renderer>().expect("asked before");
    let picture = match &was {
        Some(was) if was.size == desc.size => {
            renderer.replace_texture(was.picture, &image);
            was.picture
        }
        _ => renderer.upload_texture_with(&image, TextureOptions::COLOR),
    };
    let mut swaps: Vec<(Handle<Material>, Handle<Material>)> = Vec::new();
    for (_, shared) in shared.iter().enumerate().filter(|(slot, _)| painted(*slot)) {
        let Some(own) = renderer.material_desc(*shared).copied() else {
            continue;
        };
        if own.graph.is_some() || swaps.iter().any(|(of, _)| of == shared) {
            continue;
        }
        let mut wears = MaterialDesc {
            base_color: [1.0, 1.0, 1.0, own.base_color[3]],
            base_color_texture: Some(picture.into()),
            metallic: desc.paint.metallic,
            roughness: desc.paint.roughness,
            metallic_roughness_texture: None,
            ..own
        };
        wears.extensions.clearcoat = desc.paint.clearcoat;
        wears.clearcoat_texture = None;
        swaps.push((*shared, renderer.create_material(wears)));
    }
    // The old ones go as the new are on.
    for (shared, own) in &swaps {
        let now = was
            .iter()
            .flat_map(|was| &was.swaps)
            .find(|(of, _)| of == shared);
        swap_slot(world, entity, now.map_or(*shared, |(_, old)| *old), *own);
    }
    if let Some(was) = was {
        for (shared, old) in &was.swaps {
            swap_slot(world, entity, *old, *shared);
        }
        let renderer = world.resource_mut::<Renderer>().expect("asked before");
        for (_, old) in was.swaps {
            renderer.remove_material(old);
        }
        if was.picture != picture {
            renderer.remove_texture(was.picture);
        }
    }
    // What stands in for it from afar was made without it.
    crate::impostors::release(world, entity);
    world.remove::<MeshImpostor>(entity);
    let worn = Worn {
        version,
        size: desc.size,
        picture,
        swaps,
    };
    let _ = world.insert(entity, worn);
}

/// Gives an entity its shared materials back, as it goes or loses its livery.
pub(crate) fn release(world: &mut World, entity: Entity) {
    let Some(worn) = world.remove::<Worn>(entity) else {
        return;
    };
    for (shared, own) in &worn.swaps {
        swap_slot(world, entity, *own, *shared);
    }
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        for (_, own) in worn.swaps {
            renderer.remove_material(own);
        }
        renderer.remove_texture(worn.picture);
    }
}
