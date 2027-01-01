//! Entities that dent, in the engine (ABI 1.66, ADR 0167): what hits them, and their meshes.
//!
//! After each step of the physics [`update_impacts`] gives an entity with a
//! [`Deformable`](ackee_script_host::Deformable) what the contacts changed its speed by, or that of
//! what hit it where it does not move. [`draw`] then draws it, and its parts, with meshes of their
//! own that go in where the dents are.

use std::collections::HashMap;

use ackee_asset::MeshData;
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_destruction::{MeshInput, dent_mesh};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_render::{GpuMesh, MeshImpostor, MeshLods, MeshParts, MeshRenderer, Renderer};
use ackee_scene::format::MeshDesc;
use ackee_script_host::{Deformable, Dented};

use ackee_scene::SceneEntity;

use crate::game::GameAssets;

/// How fast the bodies moved a step ago (a resource, while anything dents).
#[derive(Debug, Default)]
struct Moved(HashMap<u64, Vec3>);

/// The meshes an entity was given to be dented, and as they were.
#[derive(Debug)]
struct DentedMesh {
    whole: Vec<MeshData>,
    handles: Vec<Handle<GpuMesh>>,
}

impl Component for DentedMesh {}

/// The version of a deformable entity that is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn(u64);

impl Component for Drawn {}

/// After a step of the physics: what was hit is dented. On a client the server's word is awaited.
pub(crate) fn update_impacts(world: &mut World) {
    let mut all: Vec<Entity> = (world.query_ref::<(Entity, &Deformable)>())
        .map(|(entity, _)| entity)
        .collect();
    if all.is_empty() {
        world.remove_resource::<Moved>();
        return;
    }
    ackee_script_host::find_parts(world);
    let client = (world.resource::<ackee_net::NetRole>())
        .is_some_and(|role| *role == ackee_net::NetRole::Client);
    if client {
        return;
    }
    all.sort_unstable_by_key(|entity| entity.to_bits());
    let was = world.remove_resource::<Moved>().unwrap_or_default().0;
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let now: HashMap<u64, Vec3> = (physics.moving_bodies(LayerMask::ALL).into_iter())
        .map(|(entity, velocity)| (entity.to_bits(), velocity))
        .collect();
    // No contact changed a speed by more than it changed: one keeps its last impulse while the two
    // part.
    let changed = |entity: Entity, impulse: f32| {
        let (was, now) = (was.get(&entity.to_bits())?, now.get(&entity.to_bits())?);
        let mass = physics.mass(entity).filter(|mass| *mass > 0.0)?;
        Some((impulse / mass).min(was.distance(*now)))
    };
    let mut hits = Vec::new();
    for &entity in &all {
        for contact in physics.contacts(entity) {
            let push: f32 = contact.points.iter().map(|p| p.impulse).sum();
            if push <= 0.0 {
                continue;
            }
            let size = contact.impulse.length();
            let change = changed(entity, size).or_else(|| changed(contact.other, size));
            let Some(change) = change else {
                continue;
            };
            let at = (contact.points.iter())
                .map(|p| p.point * p.impulse)
                .sum::<Vec3>()
                / push;
            let way = contact.impulse.normalize_or_zero();
            hits.push((entity, contact.other, at, way, change));
        }
    }
    for (entity, other, at, way, change) in hits {
        ackee_script_host::deform_hit(world, entity, other, at, way, change);
    }
    world.insert_resource(Moved(now));
}

/// Draws what has changed of the deformable entities and their parts.
pub(crate) fn draw(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    let mut stale: Vec<(Entity, u64, Vec<Dented>)> = (world.query_ref::<(Entity, &Deformable)>())
        .filter(|(entity, d)| world.get::<Drawn>(*entity).map_or(0, |drawn| drawn.0) != d.version)
        .map(|(entity, d)| (entity, d.version, d.drawn(entity)))
        .collect();
    stale.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    for (entity, version, drawn) in stale {
        ackee_core::profile_scope!("deform::draw");
        let deepest = world
            .get::<ackee_script_host::DeformableData>(entity)
            .map_or(0.0, |data| data.deepest);
        for dented in drawn {
            dent(world, &dented, deepest);
        }
        let _ = world.insert(entity, Drawn(version));
    }
}

/// Gives an entity meshes of its own, once it has a dent to show, and dents them.
fn dent(world: &mut World, dented: &Dented, deepest: f32) {
    let entity = dented.entity;
    if world.get::<DentedMesh>(entity).is_none() {
        if dented.dents.is_empty() || world.get::<MeshRenderer>(entity).is_none() {
            return;
        }
        let Some(whole) = whole_meshes(world, entity) else {
            return;
        };
        let renderer = world.resource_mut::<Renderer>().expect("asked before");
        let handles: Vec<_> = whole.iter().map(|m| renderer.upload_mesh(m)).collect();
        if let Some(own) = world.get_mut::<MeshRenderer>(entity) {
            own.mesh = handles[0];
        }
        if let Some(parts) = world.get_mut::<MeshParts>(entity) {
            for (part, handle) in parts.parts.iter_mut().zip(&handles[1..]) {
                part.mesh = *handle;
            }
        }
        // What stands in for it from afar has no dents.
        crate::impostors::release(world, entity);
        world.remove::<MeshImpostor>(entity);
        world.remove::<MeshLods>(entity);
        let _ = world.insert(entity, DentedMesh { whole, handles });
    }
    // Dents are in metres, and a mesh in its entity's scale.
    let scale = match entity_scale(world, entity) {
        Some(scale) if scale.abs().min_element() > 1e-6 => scale,
        _ => return,
    };
    let (turn, at) = (dented.place.rotation, dented.place.translation);
    let into = |p: [f32; 3]| (turn * (Vec3::from_array(p) * scale) + at).to_array();
    let back = |v: [f32; 3]| (turn.inverse() * Vec3::from_array(v) / scale).to_array();
    let Some(own) = world.get::<DentedMesh>(entity) else {
        return;
    };
    let meshes: Vec<(Handle<GpuMesh>, MeshData)> = (own.handles.iter().zip(&own.whole))
        .map(|(handle, whole)| {
            let mut mesh = whole.clone();
            let mut input = MeshInput {
                positions: std::mem::take(&mut mesh.positions),
                normals: std::mem::take(&mut mesh.normals),
                uvs: Vec::new(),
                indices: std::mem::take(&mut mesh.indices),
            };
            let moved = dent_mesh(&mut input, &dented.dents, deepest, into, back);
            (mesh.positions, mesh.normals) = (input.positions, input.normals);
            mesh.indices = input.indices;
            if moved && !mesh.tangents.is_empty() {
                mesh.tangents = ackee_asset::fast_tangents(
                    &mesh.positions,
                    &mesh.normals,
                    &mesh.uvs,
                    &mesh.indices,
                );
            }
            (*handle, mesh)
        })
        .collect();
    let renderer = world.resource_mut::<Renderer>().expect("asked before");
    for (handle, mesh) in meshes {
        renderer.replace_mesh(handle, &mesh);
    }
}

fn entity_scale(world: &World, entity: Entity) -> Option<Vec3> {
    Some(ackee_scene::hierarchy::world_transform(world, entity)?.scale)
}

/// The meshes a scene's entity is drawn with, in the order it is: one of its own, then its parts.
pub(crate) fn whole_meshes(world: &mut World, entity: Entity) -> Option<Vec<MeshData>> {
    let mesh = world.get::<SceneEntity>(entity)?.source.mesh.clone()?;
    Some(match mesh {
        MeshDesc::Cube => vec![MeshData::cube(1.0)],
        MeshDesc::Sphere => vec![MeshData::sphere(0.5, 32, 16)],
        MeshDesc::Plane { uv_repeat } => vec![MeshData::plane(1.0, uv_repeat)],
        MeshDesc::Capsule {
            radius,
            half_height,
        } => vec![MeshData::capsule(radius, half_height, 24, 8)],
        MeshDesc::Gltf(path) | MeshDesc::Virtual(path) => {
            let path = world.resource::<GameAssets>()?.root.join(path);
            let meshes = crate::game::with_model(world, &path, |model| {
                (model.primitives.iter())
                    .map(|primitive| primitive.mesh.clone())
                    .collect::<Vec<_>>()
            })?;
            (!meshes.is_empty()).then_some(meshes)?
        }
    })
}

/// Gives back the meshes of an entity that goes.
pub(crate) fn release(world: &mut World, entity: Entity) {
    if let Some(own) = world.remove::<DentedMesh>(entity)
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        for handle in own.handles {
            renderer.remove_mesh(handle);
        }
    }
}
