//! Destruction in the engine (Phase 62b): an entity with a `destructible` section is one body
//! made of the pieces its fracture asset breaks its mesh into, until damage parts them.
//!
//! **Pieces.** Each piece is a child entity of the body that holds it, with a convex hull
//! collider of its own (attached to that body, so an unbroken collection is one compound
//! body) and its mesh in two parts: the outside with the entity's material, and the faces the
//! breaks made with the fracture's interior colour.
//!
//! **Damage.** Gameplay's blows ([`damage_at`]) and the contact forces on a piece over the
//! section's threshold strain the connections near where they land. Each connection's point
//! is taken into the frame of the body that holds its pieces. A connection strained past its
//! limit breaks. After the physics step, the pieces still joined form islands
//! ([`ackee_destruction::FractureState::islands`]):
//! - the island holding the anchor (the bottom of an anchored wall) or else the first island
//!   stays on the original body;
//! - every other island gets a body of its own, with the old body's velocity: fixed for
//!   another anchored island, dynamic for the rest.
//!
//! **Debris** (every body but the original) fades after `debris_seconds`: its pieces shrink over
//! the next second and it goes, despawned rather than pooled. Past the budget
//! ([`DestructionSettings::debris_budget`]) the oldest goes at once. A static body that loses
//! pieces asks the navigation mesh to rebuild under it.
//!
//! **Rollback.** [`snapshot_destruction`] and [`restore_destruction`] carry which connections
//! hold and which body each piece is on beside a physics snapshot
//! ([`crate::rollback::SimulationSnapshot`]), so a rollback puts broken pieces back.
//!
//! **Networking.** The server breaks; clients do not take damage of their own. A server's
//! breaks go out as `wire::FRACTURE` messages, and a joining client is sent each collection's
//! broken connections. A client breaks the same connections and moves its own debris, as
//! cosmetic ragdolls are.
//!
//! **Saves** write the broken connections into the section, and a load breaks them again.
//!
//! Everything runs on the fixed step in entity and index order.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_core::{FixedTime, Handle};
use ackee_destruction::{FractureState, GeometryCollection, MeshInput};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{Collider, ColliderMesh, MeshGeometry, Physics, RigidBody};
use ackee_render::{GpuMesh, Material, MaterialDesc, MeshRenderer, Renderer};
use ackee_scene::destruction::{DestructibleDesc, FractureAsset, FractureMesh};
use ackee_scene::format::{BodyKind, ColliderDesc, RigidBodyDesc, ShapeDesc};
use ackee_scene::hierarchy::{set_parent, world_transform};
use ackee_scene::{Name, Transform};

use crate::game::{GameAssets, despawn_entity};

/// The name a fracture asset's cooked collection is stored under.
pub fn collection_name(fracture: &str) -> String {
    format!("{fracture}.collection")
}

/// A fracture asset's mesh as fracture takes it.
pub fn fracture_mesh(asset_root: &Path, asset: &FractureAsset) -> Result<MeshInput, String> {
    match &asset.mesh {
        FractureMesh::Box { half_extents } => Ok(ackee_destruction::cuboid(*half_extents)),
        FractureMesh::Gltf(path) => {
            // The triangles only: its image files are not read.
            let (model, _) = ackee_asset::load_gltf_deferred(asset_root.join(path))
                .map_err(|e| format!("cannot load `{path}`: {e}"))?;
            let mesh = &model
                .primitives
                .first()
                .ok_or_else(|| format!("`{path}` has no mesh"))?
                .mesh;
            Ok(MeshInput {
                positions: mesh.positions.clone(),
                normals: mesh.normals.clone(),
                uvs: mesh.uvs.clone(),
                indices: mesh.indices.clone(),
            }
            .welded())
        }
    }
}

/// Reads a fracture asset (relative to `asset_root`) and breaks its mesh: what the cook
/// stores, and what a loose run computes when it loads.
pub fn build_collection(
    asset_root: &Path,
    fracture: &str,
) -> Result<(FractureAsset, GeometryCollection), String> {
    let text = ackee_vfs::read_to_string(asset_root.join(fracture))
        .map_err(|e| format!("cannot read `{fracture}`: {e}"))?;
    let asset = FractureAsset::parse(&text).map_err(|e| format!("`{fracture}`: {e}"))?;
    let mesh = fracture_mesh(asset_root, &asset)?;
    let collection = ackee_destruction::fracture(&mesh, &asset.settings)
        .map_err(|e| format!("`{fracture}`: {e}"))?;
    Ok((asset, collection))
}

/// Collections already broken this run, by fracture asset.
#[derive(Debug, Default)]
pub struct DestructionAssets {
    loaded: HashMap<PathBuf, (FractureAsset, Arc<GeometryCollection>)>,
}

/// A fracture asset's collection: the cooked one in a pack, or broken now and kept.
pub fn load_collection(
    world: &mut World,
    asset_root: &Path,
    fracture: &str,
) -> Result<(FractureAsset, Arc<GeometryCollection>), String> {
    let key = asset_root.join(fracture);
    if world.resource::<DestructionAssets>().is_none() {
        world.insert_resource(DestructionAssets::default());
    }
    if let Some(found) = world
        .resource::<DestructionAssets>()
        .and_then(|a| a.loaded.get(&key))
    {
        return Ok(found.clone());
    }
    let cooked = ackee_vfs::read_packed(asset_root.join(collection_name(fracture)));
    let loaded = match cooked {
        Some(bytes) => {
            let bytes = bytes.map_err(|e| e.to_string())?;
            let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            let asset_text = ackee_vfs::read_to_string(&key)
                .map_err(|e| format!("cannot read `{fracture}`: {e}"))?;
            let asset = FractureAsset::parse(&asset_text)?;
            (asset, GeometryCollection::from_ron(&text)?)
        }
        None => build_collection(asset_root, fracture)?,
    };
    let loaded = (loaded.0, Arc::new(loaded.1));
    world
        .resource_mut::<DestructionAssets>()
        .expect("inserted above")
        .loaded
        .insert(key, loaded.clone());
    Ok(loaded)
}

/// How destruction behaves in this game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DestructionSettings {
    /// The most debris bodies at once; past it the oldest goes.
    pub debris_budget: usize,
}

impl Default for DestructionSettings {
    fn default() -> Self {
        Self { debris_budget: 64 }
    }
}

/// A `destructible` section waiting for its entity's first fixed step, with the collider the
/// scene gave the entity, which its pieces copy (their shape aside) instead of the entity
/// having it.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingDestructible(pub DestructibleDesc, pub Option<ColliderDesc>);

impl Component for PendingDestructible {}

/// A piece's entity: which collection and which piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceOf {
    pub root: Entity,
    pub piece: u32,
}

impl Component for PieceOf {}

/// A body broken off a collection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Debris {
    pub root: Entity,
    /// Seconds since it broke off.
    pub age: f32,
}

impl Component for Debris {}

/// A piece's outside and inside meshes, where there is a renderer.
type PieceMeshes = (Option<Handle<GpuMesh>>, Option<Handle<GpuMesh>>);

/// A collection in play, on its original entity.
#[derive(Debug)]
pub struct Destructible {
    pub desc: DestructibleDesc,
    pub collection: Arc<GeometryCollection>,
    pub state: FractureState,
    /// The body each piece is on; `None` once its debris has gone.
    body_of: Vec<Option<Entity>>,
    piece_entity: Vec<Option<Entity>>,
    /// Each piece's outside and inside meshes, uploaded once.
    meshes: Vec<PieceMeshes>,
    outer: Option<Handle<Material>>,
    interior: Option<Handle<Material>>,
    /// The collider every piece copies, its shape aside.
    collider: ColliderDesc,
    /// Kilograms a cubic metre.
    density: f32,
    /// Connections broke since the islands were last made.
    dirty: bool,
    /// Breaks a server has not sent yet.
    pub(crate) unsent: Vec<u32>,
    /// Blows since the islands were last made: where, how far they reached and how hard, to
    /// throw what they break off.
    blows: Vec<(Vec3, f32, f32)>,
}

/// How fast a blow throws what it breaks off, metres a second per unit of damage, and the
/// fastest it throws anything.
const BLOW_SPEED: f32 = 0.03;
const MAX_BLOW_SPEED: f32 = 8.0;

impl Component for Destructible {}

impl Destructible {
    /// How many pieces are no longer on the original body.
    pub fn pieces_off(&self, root: Entity) -> usize {
        self.body_of.iter().filter(|b| **b != Some(root)).count()
    }

    pub fn piece_count(&self) -> usize {
        self.collection.pieces.len()
    }
}

/// The body a damage call names, whichever of its entities it was given.
fn root_of(world: &World, entity: Entity) -> Option<Entity> {
    if world.get::<Destructible>(entity).is_some() {
        return Some(entity);
    }
    if let Some(piece) = world.get::<PieceOf>(entity) {
        return Some(piece.root);
    }
    world.get::<Debris>(entity).map(|d| d.root)
}

fn to_world(frame: &Transform, p: Vec3) -> Vec3 {
    frame.translation + frame.rotation * (p * frame.scale)
}

/// Strains the collection's connections near `point` (world space). Returns how many broke.
fn strain(
    world: &World,
    root: Entity,
    d: &mut Destructible,
    point: Vec3,
    radius: f32,
    amount: f32,
) -> u32 {
    let mut frames: BTreeMap<u64, Option<Transform>> = BTreeMap::new();
    let mut broke = 0;
    d.blows.push((point, radius, amount));
    for i in 0..d.collection.connections.len() {
        if d.state.broken[i] {
            continue;
        }
        let c = d.collection.connections[i];
        let Some(body) = d.body_of[c.a as usize] else {
            continue;
        };
        let frame = *frames
            .entry(body.to_bits())
            .or_insert_with(|| world_transform(world, body));
        let Some(frame) = frame else { continue };
        let at = to_world(&frame, Vec3::from(c.point));
        let distance = at.distance(point);
        if distance >= radius {
            continue;
        }
        if d.state
            .strain_connection(&d.collection, i, amount * (1.0 - distance / radius))
        {
            broke += 1;
            d.unsent.push(i as u32);
            d.dirty = true;
        }
    }
    let _ = root;
    broke
}

/// Damages destructibles near `point` (world space) within `radius` metres by up to `amount`,
/// less with distance: `entity`'s collection (any of its entities), or every collection when
/// `None`. Returns how many connections broke. A networked client takes no damage of its own:
/// the server says what breaks.
pub fn damage_at(
    world: &mut World,
    entity: Option<Entity>,
    point: Vec3,
    radius: f32,
    amount: f32,
) -> u32 {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| *r == ackee_net::NetRole::Client)
    {
        return 0;
    }
    if !(radius > 0.0 && amount > 0.0 && point.is_finite()) {
        return 0;
    }
    let roots: Vec<Entity> = match entity {
        Some(e) => root_of(world, e).into_iter().collect(),
        None => {
            let mut all: Vec<Entity> = world
                .query_ref::<(Entity, &Destructible)>()
                .map(|(e, _)| e)
                .collect();
            all.sort_by_key(|e| e.to_bits());
            all
        }
    };
    let mut broke = 0;
    for root in roots {
        let Some(mut d) = world.remove::<Destructible>(root) else {
            continue;
        };
        broke += strain(world, root, &mut d, point, radius, amount);
        let _ = world.insert(root, d);
    }
    broke
}

/// Breaks connections by index, as a server or a save said.
pub fn apply_breaks(world: &mut World, root: Entity, connections: &[u32]) -> bool {
    let Some(d) = world.get_mut::<Destructible>(root) else {
        return false;
    };
    let changed = d.state.break_connections(connections);
    d.dirty |= changed;
    changed
}

/// Breaks every connection still holding: the whole collection comes apart.
pub fn shatter(world: &mut World, entity: Entity) -> u32 {
    let Some(root) = root_of(world, entity) else {
        return 0;
    };
    let Some(d) = world.get_mut::<Destructible>(root) else {
        return 0;
    };
    let all: Vec<u32> = (0..d.state.broken.len() as u32)
        .filter(|&i| !d.state.broken[i as usize])
        .collect();
    d.state.break_connections(&all);
    d.unsent.extend(&all);
    d.dirty |= !all.is_empty();
    all.len() as u32
}

/// The piece meshes, uploaded the first time a collection is used.
fn piece_meshes(renderer: &mut Renderer, collection: &GeometryCollection) -> Vec<PieceMeshes> {
    collection
        .pieces
        .iter()
        .map(|piece| {
            let split = piece.interior_start as usize;
            let mut part = |indices: &[u32]| {
                (!indices.is_empty()).then(|| {
                    renderer.upload_mesh(&MeshData {
                        positions: piece.positions.clone(),
                        normals: piece.normals.clone(),
                        uvs: piece.uvs.clone(),
                        indices: indices.to_vec(),
                        ..Default::default()
                    })
                })
            };
            let outside = part(&piece.indices[..split]);
            (outside, part(&piece.indices[split..]))
        })
        .collect()
}

/// First fixed step after a destructible entity spawned: its collection is loaded and its body
/// made of pieces. Before the physics step, so the body is made of the pieces from the start.
pub fn activate_destructibles(world: &mut World) {
    let mut pending: Vec<(Entity, DestructibleDesc, Option<ColliderDesc>)> = world
        .query_ref::<(Entity, &PendingDestructible)>()
        .map(|(e, p)| (e, p.0.clone(), p.1.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|(e, _, _)| e.to_bits());
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    for (entity, desc, scene_collider) in pending {
        world.remove::<PendingDestructible>(entity);
        let (asset, collection) = match load_collection(world, &root, &desc.fracture) {
            Ok(loaded) => loaded,
            Err(error) => {
                ackee_core::log::error!(%error, "a destructible cannot be broken; it stays whole");
                continue;
            }
        };
        // The entity's own look becomes the pieces' outside.
        let outer = world.remove::<MeshRenderer>(entity).map(|m| m.material);
        let headless = ackee_render::is_headless(world);
        let (meshes, interior) = match world.resource_mut::<Renderer>() {
            Some(renderer) if !headless => {
                let interior = asset.interior_color.map(|color| {
                    renderer.create_material(MaterialDesc {
                        base_color: color,
                        ..Default::default()
                    })
                });
                (piece_meshes(renderer, &collection), interior)
            }
            _ => (vec![(None, None); collection.pieces.len()], None),
        };
        let body = world
            .get::<RigidBody>(entity)
            .map(|b| b.0)
            .unwrap_or_default();
        if world.get::<RigidBody>(entity).is_none() {
            let _ = world.insert(entity, RigidBody(body));
        }
        let density = body
            .mass
            .filter(|m| *m > 0.0)
            .map_or(1000.0, |m| m / collection.source_volume.max(1e-6));
        let collider = scene_collider.unwrap_or_default();
        let mut state = FractureState::new(&collection, desc.anchored);
        // A save's breaks, broken again: the pieces start on the body and part at the first
        // step.
        let dirty = state.break_connections(&desc.broken);
        let count = collection.pieces.len();
        let mut d = Destructible {
            desc: desc.clone(),
            collection,
            state,
            body_of: vec![Some(entity); count],
            piece_entity: vec![None; count],
            meshes,
            outer,
            interior: interior.or(outer),
            collider,
            density,
            dirty,
            unsent: Vec::new(),
            blows: Vec::new(),
        };
        for piece in 0..count {
            d.piece_entity[piece] = Some(spawn_piece(world, entity, &d, piece, entity));
        }
        // A static collection is made of its pieces now, not of the collider the scene gave
        // it, which the navigation mesh was baked from (or never saw): the mesh under it is
        // rebuilt from the pieces, so a wall blocks the way until it breaks.
        if body.kind == BodyKind::Fixed {
            rebuild_navigation(world, entity, &d);
        }
        let _ = world.insert(entity, d);
    }
}

/// A piece's entity under `body`: its collider and its two meshes.
fn spawn_piece(
    world: &mut World,
    root: Entity,
    d: &Destructible,
    piece: usize,
    body: Entity,
) -> Entity {
    let data = &d.collection.pieces[piece];
    let mut collider = d.collider.clone();
    collider.shape = ShapeDesc::ConvexHull {
        mesh: format!("piece {piece}"),
    };
    collider.density = d.density;
    collider.force_event_threshold = Some(d.desc.force_threshold.max(0.0));
    let entity = world.spawn_bundle((
        Name(format!("Piece {piece}")),
        Transform::default(),
        PieceOf {
            root,
            piece: piece as u32,
        },
        Collider(collider),
        ColliderMesh(Arc::new(MeshGeometry {
            vertices: data.positions.iter().map(|p| Vec3::from(*p)).collect(),
            indices: Vec::new(),
        })),
    ));
    let _ = set_parent(world, entity, Some(body), false);
    let (outside, inside) = d.meshes[piece];
    if let (Some(mesh), Some(material)) = (outside, d.outer) {
        let _ = world.insert(entity, MeshRenderer { mesh, material });
    }
    if let (Some(mesh), Some(material)) = (inside, d.interior) {
        let faces = world.spawn_bundle((Name("Broken faces".into()), Transform::default()));
        let _ = world.insert(faces, MeshRenderer { mesh, material });
        let _ = set_parent(world, faces, Some(entity), false);
    }
    entity
}

/// After the physics step: contact forces damage, broken collections come apart, and debris
/// ages and goes.
pub fn update_destruction(world: &mut World) {
    let dt = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    contact_damage(world);
    let mut roots: Vec<Entity> = world
        .query_ref::<(Entity, &Destructible)>()
        .map(|(e, _)| e)
        .collect();
    roots.sort_by_key(|e| e.to_bits());
    for root in roots {
        let Some(mut d) = world.remove::<Destructible>(root) else {
            continue;
        };
        if d.dirty {
            d.dirty = false;
            regroup(world, root, &mut d);
        }
        let _ = world.insert(root, d);
    }
    age_debris(world, dt);
}

/// Where the last fixed step's force events ended, so each is read once.
#[derive(Debug, Default)]
struct ForceEventsRead(usize);

fn contact_damage(world: &mut World) {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| *r == ackee_net::NetRole::Client)
    {
        return;
    }
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let events = physics.force_events();
    let read = world.resource::<ForceEventsRead>().map_or(0, |r| r.0);
    // The list starts again each frame.
    let from = if read > events.len() { 0 } else { read };
    // Pieces of one collection pressing on each other as they part are not blows.
    let root = |e: Entity| world.get::<PieceOf>(e).map(|p| p.root);
    let hits: Vec<(Entity, f32)> = events[from..]
        .iter()
        .filter(|e| root(e.a).is_none() || root(e.a) != root(e.b))
        .flat_map(|e| {
            [
                (e.a, e.total_force_magnitude),
                (e.b, e.total_force_magnitude),
            ]
        })
        .collect();
    let total = events.len();
    world.insert_resource(ForceEventsRead(total));
    for (entity, force) in hits {
        let Some(piece) = world.get::<PieceOf>(entity).copied() else {
            continue;
        };
        let Some((threshold, scale, centre, radius)) =
            world.get::<Destructible>(piece.root).map(|d| {
                let data = &d.collection.pieces[piece.piece as usize];
                let radius = data
                    .positions
                    .iter()
                    .map(|p| Vec3::from(*p).distance(Vec3::from(data.centre)))
                    .fold(0.0, f32::max);
                (
                    d.desc.force_threshold,
                    d.desc.impact_damage,
                    data.centre,
                    radius,
                )
            })
        else {
            continue;
        };
        if force <= threshold {
            continue;
        }
        let Some(frame) = world_transform(world, entity) else {
            continue;
        };
        let at = to_world(&frame, Vec3::from(centre));
        let Some(mut d) = world.remove::<Destructible>(piece.root) else {
            continue;
        };
        strain(
            world,
            piece.root,
            &mut d,
            at,
            radius * 1.5 + 0.1,
            (force - threshold) * scale,
        );
        let _ = world.insert(piece.root, d);
    }
}

/// Gives every island of a collection a body: the original keeps one, the rest get their own.
fn regroup(world: &mut World, root: Entity, d: &mut Destructible) {
    let islands: Vec<Vec<u32>> = d
        .state
        .islands(&d.collection)
        .into_iter()
        .map(|island| {
            island
                .into_iter()
                .filter(|&p| d.body_of[p as usize].is_some())
                .collect::<Vec<u32>>()
        })
        .filter(|island| !island.is_empty())
        .collect();
    let root_kind = world
        .get::<RigidBody>(root)
        .map_or(BodyKind::Dynamic, |b| b.0.kind);
    let any_anchor = d.state.anchored.iter().any(|a| *a);
    // The island that stays on the original body.
    let stays = islands.iter().position(|island| {
        island.iter().any(|&p| d.body_of[p as usize] == Some(root))
            && (!any_anchor || root_kind != BodyKind::Fixed || d.state.anchored_island(island))
    });
    let mut claimed: Vec<Entity> = vec![root];
    let mut moved_off_root = false;
    let mut old_bodies: Vec<Entity> = Vec::new();
    for (index, island) in islands.iter().enumerate() {
        let target = if Some(index) == stays {
            root
        } else {
            let first = d.body_of[island[0] as usize].expect("filtered above");
            let together = island.iter().all(|&p| d.body_of[p as usize] == Some(first));
            if together && !claimed.contains(&first) {
                first
            } else {
                // A new body where the old one is, moving as it moved.
                let frame = world_transform(world, first).unwrap_or_default();
                let fixed = root_kind == BodyKind::Fixed && d.state.anchored_island(island);
                let (linear, angular) =
                    world
                        .resource::<Physics>()
                        .map_or((Vec3::ZERO, Vec3::ZERO), |p| {
                            (
                                p.linear_velocity(first).unwrap_or(Vec3::ZERO),
                                p.angular_velocity(first).unwrap_or(Vec3::ZERO),
                            )
                        });
                let volume: f32 = island
                    .iter()
                    .map(|&p| d.collection.pieces[p as usize].volume)
                    .sum();
                // Thrown away from the blows that broke it off.
                let centre = island
                    .iter()
                    .map(|&p| {
                        let piece = &d.collection.pieces[p as usize];
                        Vec3::from(piece.centre) * piece.volume
                    })
                    .fold(Vec3::ZERO, |a, b| a + b)
                    / volume.max(1e-9);
                let centre = to_world(&frame, centre);
                let thrown = d.blows.iter().fold(Vec3::ZERO, |v, &(at, radius, amount)| {
                    let away = centre - at;
                    let reach = (1.0 - away.length() / (radius * 2.0)).max(0.0);
                    let speed = (amount * BLOW_SPEED * reach).min(MAX_BLOW_SPEED);
                    v + away.normalize_or(Vec3::Y) * speed
                });
                let linear = linear + thrown;
                let body = RigidBodyDesc {
                    kind: if fixed {
                        BodyKind::Fixed
                    } else {
                        BodyKind::Dynamic
                    },
                    mass: Some((volume * d.density).max(1e-3)),
                    linear_velocity: linear.to_array(),
                    angular_velocity: angular.to_array(),
                    ..Default::default()
                };
                let name = world
                    .get::<Name>(root)
                    .map_or_else(|| "Debris".to_owned(), |n| format!("{} debris", n.0));
                world.spawn_bundle((
                    Name(name),
                    frame,
                    RigidBody(body),
                    Debris { root, age: 0.0 },
                ))
            }
        };
        claimed.push(target);
        for &p in island {
            let piece = p as usize;
            let current = d.body_of[piece];
            if current == Some(target) {
                continue;
            }
            if current == Some(root) {
                moved_off_root = true;
            }
            if let Some(old) = current
                && old != root
                && !old_bodies.contains(&old)
            {
                old_bodies.push(old);
            }
            if let Some(entity) = d.piece_entity[piece].take() {
                despawn_entity(world, entity);
            }
            d.piece_entity[piece] = Some(spawn_piece(world, root, d, piece, target));
            d.body_of[piece] = Some(target);
        }
    }
    // Debris bodies left with no pieces go.
    for old in old_bodies {
        if !d.body_of.contains(&Some(old)) {
            despawn_entity(world, old);
        }
    }
    d.blows.clear();
    if moved_off_root && root_kind == BodyKind::Fixed {
        rebuild_navigation(world, root, d);
    }
}

fn rebuild_navigation(world: &mut World, root: Entity, d: &Destructible) {
    let Some(frame) = world_transform(world, root) else {
        return;
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for p in d.collection.pieces.iter().flat_map(|p| p.positions.iter()) {
        let w = to_world(&frame, Vec3::from(*p));
        lo = lo.min(w);
        hi = hi.max(w);
    }
    if let Some(nav) = world.resource_mut::<ackee_nav::NavWorld>() {
        nav.request_rebuild(lo - Vec3::splat(0.5), hi + Vec3::splat(0.5));
    }
}

fn age_debris(world: &mut World, dt: f32) {
    let mut debris: Vec<(Entity, Entity, f32)> = Vec::new();
    for (entity, d) in world.query::<(Entity, &mut Debris)>() {
        d.age += dt;
        debris.push((entity, d.root, d.age));
    }
    if debris.is_empty() {
        return;
    }
    debris.sort_by_key(|(e, _, _)| e.to_bits());
    let budget = world
        .resource::<DestructionSettings>()
        .copied()
        .unwrap_or_default()
        .debris_budget;
    // Oldest first, then by entity.
    let mut by_age = debris.clone();
    by_age.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.to_bits().cmp(&b.0.to_bits())));
    let over = by_age.len().saturating_sub(budget);
    let mut gone: Vec<(Entity, Entity)> = by_age[..over].iter().map(|(e, r, _)| (*e, *r)).collect();
    for &(entity, root, age) in &debris {
        let lasts = world
            .get::<Destructible>(root)
            .map_or(6.0, |d| d.desc.debris_seconds);
        if age > lasts + 1.0 {
            if !gone.iter().any(|(e, _)| *e == entity) {
                gone.push((entity, root));
            }
        } else if age > lasts {
            // Fading: the pieces shrink away over the last second.
            let scale = (lasts + 1.0 - age).clamp(0.0, 1.0);
            let children: Vec<Entity> = world
                .get::<ackee_scene::hierarchy::Children>(entity)
                .map(|c| c.0.clone())
                .unwrap_or_default();
            for child in children {
                if let Some(t) = world.get_mut::<Transform>(child) {
                    t.scale = Vec3::splat(scale.max(1e-3));
                }
            }
        }
    }
    gone.sort_by_key(|(e, _)| e.to_bits());
    for (entity, root) in gone {
        if let Some(d) = world.get_mut::<Destructible>(root) {
            for piece in 0..d.body_of.len() {
                if d.body_of[piece] == Some(entity) {
                    d.body_of[piece] = None;
                    d.piece_entity[piece] = None;
                }
            }
        }
        despawn_entity(world, entity);
    }
}

/// Every collection's fracture state at one moment (Phase 62b), for a rollback to put back:
/// what the simulation snapshot carries beside the physics. The bodies' poses and velocities
/// are the physics snapshot's; this is which connections hold, and which body each piece is on.
#[derive(Debug, Clone, Default)]
pub struct DestructionSnapshot {
    collections: Vec<CollectionSnapshot>,
    /// Each debris body's age, by entity.
    debris: Vec<(Entity, Debris)>,
}

#[derive(Debug, Clone)]
struct CollectionSnapshot {
    root: Entity,
    state: FractureState,
    body_of: Vec<Option<Entity>>,
    dirty: bool,
    blows: Vec<(Vec3, f32, f32)>,
}

/// Copies every collection's fracture state, in entity order.
pub fn snapshot_destruction(world: &World) -> DestructionSnapshot {
    let mut collections: Vec<CollectionSnapshot> = world
        .query_ref::<(Entity, &Destructible)>()
        .map(|(root, d)| CollectionSnapshot {
            root,
            state: d.state.clone(),
            body_of: d.body_of.clone(),
            dirty: d.dirty,
            blows: d.blows.clone(),
        })
        .collect();
    collections.sort_by_key(|c| c.root.to_bits());
    let mut debris: Vec<(Entity, Debris)> = world
        .query_ref::<(Entity, &Debris)>()
        .map(|(entity, debris)| (entity, *debris))
        .collect();
    debris.sort_by_key(|(entity, _)| entity.to_bits());
    DestructionSnapshot {
        collections,
        debris,
    }
}

/// Puts the collections back as a snapshot had them, after the physics snapshot taken with it
/// has been restored: the connections that held hold again, each piece goes back on the body
/// it was on (onto the original body for one whose debris body has gone since), and a debris
/// body made since that holds no piece any more goes. Debris that was there keeps its age.
pub fn restore_destruction(world: &mut World, snapshot: &DestructionSnapshot) {
    let mut emptied: Vec<Entity> = Vec::new();
    for saved in &snapshot.collections {
        let Some(mut d) = world.remove::<Destructible>(saved.root) else {
            continue;
        };
        if d.body_of.len() == saved.body_of.len() {
            d.state = saved.state.clone();
            d.dirty = saved.dirty;
            d.blows = saved.blows.clone();
            for piece in 0..d.body_of.len() {
                let then = saved.body_of[piece]
                    .filter(|body| world.is_alive(*body))
                    .or(saved.body_of[piece].map(|_| saved.root));
                if d.body_of[piece] == then {
                    continue;
                }
                if let Some(now) = d.body_of[piece]
                    && now != saved.root
                    && !emptied.contains(&now)
                {
                    emptied.push(now);
                }
                if let Some(entity) = d.piece_entity[piece].take() {
                    despawn_entity(world, entity);
                }
                if let Some(body) = then {
                    d.piece_entity[piece] = Some(spawn_piece(world, saved.root, &d, piece, body));
                }
                d.body_of[piece] = then;
            }
            for body in emptied.iter() {
                if !d.body_of.contains(&Some(*body)) && world.get::<Debris>(*body).is_some() {
                    despawn_entity(world, *body);
                }
            }
            emptied.retain(|body| world.is_alive(*body));
        }
        let _ = world.insert(saved.root, d);
    }
    for (entity, debris) in &snapshot.debris {
        if let Some(now) = world.get_mut::<Debris>(*entity) {
            *now = *debris;
        }
    }
}

/// A hash per named destructible: its fracture state and every body its pieces are on, to the
/// bit. For game reports.
pub fn destruction_hashes(world: &World) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for (entity, d, name) in world.query_ref::<(Entity, &Destructible, &Name)>() {
        let mut h = ackee_destruction::math::Fnv(d.state.hash());
        for body in &d.body_of {
            match body.and_then(|b| world_transform(world, b)) {
                Some(t) => {
                    for x in t
                        .translation
                        .to_array()
                        .into_iter()
                        .chain(t.rotation.to_array())
                    {
                        h.f32(x);
                    }
                }
                None => h.word(0),
            }
        }
        let _ = entity;
        out.insert(name.0.clone(), h.0);
    }
    out
}

/// What a save keeps: each destructible's broken connections, into its section.
pub fn capture(world: &World, entity: Entity, desc: &mut ackee_scene::format::EntityDesc) {
    if let (Some(d), Some(section)) = (
        world.get::<Destructible>(entity),
        desc.destructible.as_mut(),
    ) {
        section.broken = d.state.broken_list();
    }
}

/// A fracture message: the destructible's network id and the connections that broke.
pub(crate) fn encode_breaks(id: u32, connections: &[u32]) -> Vec<Vec<u8>> {
    connections
        .chunks(ackee_net::wire::MAX_FRACTURE_CONNECTIONS)
        .map(|chunk| {
            let mut out = Vec::with_capacity(9 + 4 * chunk.len());
            out.push(ackee_net::wire::FRACTURE);
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            for c in chunk {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out
        })
        .collect()
}

pub(crate) fn decode_breaks(bytes: &[u8]) -> Option<(u32, Vec<u32>)> {
    let (&kind, rest) = bytes.split_first()?;
    let (id, rest) = rest.split_first_chunk::<4>()?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    if kind != ackee_net::wire::FRACTURE || rest.len() != count * 4 {
        return None;
    }
    let connections = rest
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    Some((u32::from_le_bytes(*id), connections))
}

/// On a server: the breaks since the last send, per destructible by network id, taken.
pub(crate) fn take_unsent(world: &mut World) -> Vec<(u32, Vec<u32>)> {
    let mut out = Vec::new();
    let mut roots: Vec<Entity> = world
        .query_ref::<(Entity, &Destructible)>()
        .map(|(e, _)| e)
        .collect();
    roots.sort_by_key(|e| e.to_bits());
    for root in roots {
        let Some(id) = world.get::<ackee_net::NetId>(root).copied() else {
            continue;
        };
        let Some(d) = world.get_mut::<Destructible>(root) else {
            continue;
        };
        if !d.unsent.is_empty() {
            out.push((id.0, std::mem::take(&mut d.unsent)));
        }
    }
    out
}

/// Every destructible's broken connections, for a client that joins.
pub(crate) fn all_broken(world: &World) -> Vec<(u32, Vec<u32>)> {
    let mut out: Vec<(u32, Vec<u32>)> = world
        .query_ref::<(&ackee_net::NetId, &Destructible)>()
        .map(|(id, d)| (id.0, d.state.broken_list()))
        .filter(|(_, broken)| !broken.is_empty())
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out
}

/// On a client: a fracture message from the server.
pub(crate) fn apply_message(world: &mut World, bytes: &[u8]) -> bool {
    let Some((id, connections)) = decode_breaks(bytes) else {
        return false;
    };
    let Some(root) = world
        .resource::<ackee_net::NetEntityMap>()
        .and_then(|map| map.entity(world, ackee_net::NetId(id)))
    else {
        return true;
    };
    apply_breaks(world, root, &connections);
    true
}
