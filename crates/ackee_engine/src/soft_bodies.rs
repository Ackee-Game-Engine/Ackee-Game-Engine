//! Soft bodies in the engine (Phase 62c): an entity with a `soft_body` section is its mesh on
//! a cage of tetrahedra ([`ackee_destruction::soft`]), stepped on the fixed step after the
//! physics and pushed out of the physics colliders.
//!
//! The entity's transform follows the cage: its translation is the particles' centre, its
//! rotation identity and its scale one, and its mesh (a copy of its own, uploaded for it) is
//! rewritten each step with the vertices where the cage carried them, relative to that centre.
//! The colliders push the particles; the particles do not push the bodies back. A soft body has
//! no rigid body or collider of its own, as a garment has none. A rollback puts the particles
//! back with the physics ([`snapshot_soft_bodies`], [`crate::rollback`]).

use std::collections::BTreeMap;

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_core::{FixedTime, Handle};
use ackee_destruction::{Collide, MeshInput, SoftBody, SoftSettings, TetMesh};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_render::{GpuMesh, MeshRenderer, Renderer};
use ackee_scene::format::MeshDesc;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::{Name, Transform};

use crate::game::GameAssets;

/// A `soft_body` section waiting for its entity's first fixed step, with the mesh it squashes.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingSoftBody(pub SoftSettings, pub Option<MeshDesc>);

impl Component for PendingSoftBody {}

/// A soft body in play.
#[derive(Debug)]
pub struct SoftBodyState {
    pub body: SoftBody,
    pub cage: TetMesh,
    /// The mesh as drawn: its vertices are rewritten each step.
    mesh: MeshData,
    handle: Option<Handle<GpuMesh>>,
}

impl Component for SoftBodyState {}

impl SoftBodyState {
    /// Its volume now over its volume at rest.
    pub fn volume_ratio(&self) -> f32 {
        self.body.volume() / self.body.rest_volume().max(1e-9)
    }
}

/// The physics colliders, as a soft body meets them.
struct Colliders<'a>(&'a Physics);

impl Collide for Colliders<'_> {
    fn push_out(&self, p: [f32; 3]) -> Option<([f32; 3], [f32; 3])> {
        let point = Vec3::from(p);
        let hit = self.0.project_point(point, 4.0, false, LayerMask::ALL)?;
        if !hit.inside {
            return None;
        }
        let out = hit.point - point;
        let normal = if out.length_squared() > 1e-12 {
            out.normalize()
        } else {
            Vec3::Y
        };
        // Just past the surface, so the next substep starts outside.
        Some(((hit.point + normal * 1e-4).to_array(), normal.to_array()))
    }
}

fn cpu_mesh(world: &World, desc: Option<&MeshDesc>) -> Option<MeshData> {
    Some(match desc? {
        MeshDesc::Cube => MeshData::cube(1.0),
        MeshDesc::Sphere => MeshData::sphere(0.5, 24, 12),
        MeshDesc::Capsule {
            radius,
            half_height,
        } => MeshData::capsule(*radius, *half_height, 16, 6),
        MeshDesc::Gltf(path) => {
            let root = world.resource::<GameAssets>()?.root.clone();
            // The triangles only: its image files are not read.
            ackee_asset::load_gltf_deferred(root.join(path))
                .ok()?
                .0
                .primitives
                .first()?
                .mesh
                .clone()
        }
        MeshDesc::Plane { .. } | MeshDesc::Virtual(_) => return None,
    })
}

/// Smooth normals from the triangles each vertex is in.
fn normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut out = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let (a, b, c) = (
            Vec3::from(positions[t[0] as usize]),
            Vec3::from(positions[t[1] as usize]),
            Vec3::from(positions[t[2] as usize]),
        );
        let n = (b - a).cross(c - a);
        for &i in t {
            out[i as usize] += n;
        }
    }
    out.into_iter()
        .map(|n| n.normalize_or(Vec3::Y).to_array())
        .collect()
}

/// Makes waiting soft bodies' cages.
fn activate(world: &mut World) {
    let mut pending: Vec<(Entity, SoftSettings, Option<MeshDesc>)> = world
        .query_ref::<(Entity, &PendingSoftBody)>()
        .map(|(e, p)| (e, p.0.clone(), p.1.clone()))
        .collect();
    pending.sort_by_key(|(e, _, _)| e.to_bits());
    for (entity, settings, mesh_desc) in pending {
        world.remove::<PendingSoftBody>(entity);
        let Some(mesh) = cpu_mesh(world, mesh_desc.as_ref()) else {
            ackee_core::log::error!("a soft body needs a cube, sphere, capsule or glTF mesh");
            continue;
        };
        let input = MeshInput {
            positions: mesh.positions.clone(),
            normals: mesh.normals.clone(),
            uvs: mesh.uvs.clone(),
            indices: mesh.indices.clone(),
        }
        .welded();
        let cage = match ackee_destruction::tetrahedralize(&input, settings.resolution) {
            Ok(cage) => cage,
            Err(error) => {
                ackee_core::log::error!(%error, "a soft body cannot be caged");
                continue;
            }
        };
        let frame = world_transform(world, entity).unwrap_or_default();
        let body = SoftBody::new(&cage, settings, |p| {
            (frame.translation + frame.rotation * (Vec3::from(p) * frame.scale)).to_array()
        });
        // A mesh of its own to rewrite.
        let handle = match (
            world.get::<MeshRenderer>(entity).copied(),
            world.resource_mut::<Renderer>(),
        ) {
            (Some(renderer_component), Some(renderer)) => {
                let handle = renderer.upload_mesh(&mesh);
                let _ = world.insert(
                    entity,
                    MeshRenderer {
                        mesh: handle,
                        material: renderer_component.material,
                    },
                );
                Some(handle)
            }
            _ => None,
        };
        let mut state = SoftBodyState {
            body,
            cage,
            mesh,
            handle,
        };
        place(world, entity, &mut state);
        let _ = world.insert(entity, state);
    }
}

/// The entity's transform at the cage's centre, and its mesh where the cage carried it.
fn place(world: &mut World, entity: Entity, state: &mut SoftBodyState) {
    let centre = Vec3::from(state.body.centre());
    let deformed = state.body.deform(&state.cage.embedding);
    state.mesh.positions = deformed
        .iter()
        .map(|p| (Vec3::from(*p) - centre).to_array())
        .collect();
    state.mesh.normals = normals(&state.mesh.positions, &state.mesh.indices);
    state.mesh.tangents.clear();
    if let Some(t) = world.get_mut::<Transform>(entity) {
        *t = Transform {
            translation: centre,
            ..Default::default()
        };
    }
    if let (Some(handle), Some(renderer)) = (state.handle, world.resource_mut::<Renderer>()) {
        renderer.replace_mesh(handle, &state.mesh);
    }
}

/// Fixed update, after the physics and destruction: every soft body steps, in entity order.
pub fn update_soft_bodies(world: &mut World) {
    activate(world);
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &SoftBodyState)>()
        .map(|(e, _)| e)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_by_key(|e| e.to_bits());
    let dt = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    let gravity = world
        .resource::<Physics>()
        .map_or(Vec3::new(0.0, -9.81, 0.0), Physics::gravity);
    for entity in entities {
        let Some(mut state) = world.remove::<SoftBodyState>(entity) else {
            continue;
        };
        match world.resource::<Physics>() {
            Some(physics) => state.body.step(dt, gravity.to_array(), &Colliders(physics)),
            None => state.body.step(
                dt,
                gravity.to_array(),
                &ackee_destruction::Ground(f32::NEG_INFINITY),
            ),
        }
        place(world, entity, &mut state);
        let _ = world.insert(entity, state);
    }
}

/// Pushes a soft body: the particles within `radius` of `point` share `impulse`.
pub fn apply_impulse(
    world: &mut World,
    entity: Entity,
    point: Vec3,
    radius: f32,
    impulse: Vec3,
) -> bool {
    match world.get_mut::<SoftBodyState>(entity) {
        Some(state) => {
            state
                .body
                .apply_impulse(point.to_array(), radius.max(0.0), impulse.to_array());
            true
        }
        None => false,
    }
}

/// Every soft body's particles at one moment (Phase 62c), for a rollback to put back: what the
/// simulation snapshot carries beside the physics.
#[derive(Debug, Clone, Default)]
pub struct SoftBodySnapshot(Vec<(Entity, SoftBody)>);

/// Copies every soft body's state, in entity order.
pub fn snapshot_soft_bodies(world: &World) -> SoftBodySnapshot {
    let mut bodies: Vec<(Entity, SoftBody)> = world
        .query_ref::<(Entity, &SoftBodyState)>()
        .map(|(entity, state)| (entity, state.body.clone()))
        .collect();
    bodies.sort_by_key(|(entity, _)| entity.to_bits());
    SoftBodySnapshot(bodies)
}

/// Puts the soft bodies back as a snapshot had them: their particles, and the entity and mesh
/// that follow the cage. A soft body made since keeps its own state.
pub fn restore_soft_bodies(world: &mut World, snapshot: &SoftBodySnapshot) {
    for (entity, body) in &snapshot.0 {
        let Some(mut state) = world.remove::<SoftBodyState>(*entity) else {
            continue;
        };
        state.body = body.clone();
        place(world, *entity, &mut state);
        let _ = world.insert(*entity, state);
    }
}

/// A hash of every named soft body's particles, for game reports.
pub fn soft_body_hashes(world: &World) -> BTreeMap<String, u64> {
    world
        .query_ref::<(&Name, &SoftBodyState)>()
        .map(|(name, state)| (name.0.clone(), state.body.hash()))
        .collect()
}
