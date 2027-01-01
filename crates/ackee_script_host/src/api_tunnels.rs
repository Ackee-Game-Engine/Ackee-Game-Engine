//! ABI 1.60 engine functions (ADR 0160): tunnels through a terrain.
//!
//! A tunnel is an entity: its [`TunnelData`] is a query term, its geometry a runtime mesh
//! (ABI 1.54), and its openings holes in the terrain's cells. [`terrain_tunnel_create`] cuts
//! and spawns at once, so a height query in the same frame finds the opening. The rule
//! `terrain.tunnels` ([`update_tunnels`]) then keeps the ground as the entities say: a tunnel
//! despawned any way at all has its openings filled, and one whose `radius` a system wrote is
//! built again.

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::world_edits::{EditMaterialDesc, TunnelEditDesc, runs_of};
use ackee_script_api::*;
use ackee_terrain::tunnel::{self, Shelter, TunnelMesh, TunnelPlan};
use ackee_terrain::{Terrain, TerrainStream, edit};

use crate::api::HostState;
use crate::api_ground::may_edit;
use crate::api_meshes::{
    RuntimeMaterialSource, RuntimeMeshData, RuntimeMeshes, RuntimeSubmesh, meshes, wear,
};
use crate::api_terraform::{MAX_PATH_POINTS, note};
use crate::{from_abi_entity, to_abi_entity};

/// A tunnel's runtime values: the query term `"Tunnel"` ([`AckeeTunnelData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TunnelData {
    pub radius: f32,
    pub height: f32,
    pub length: f32,
    pub openings: u32,
}

impl Component for TunnelData {}

const _: () = {
    assert!(size_of::<TunnelData>() == size_of::<AckeeTunnelData>());
    assert!(
        std::mem::offset_of!(TunnelData, openings)
            == std::mem::offset_of!(AckeeTunnelData, openings)
    );
};

/// What a tunnel was built from and what it did to the ground.
#[derive(Debug)]
struct Built {
    entity: Entity,
    terrain: Entity,
    /// In the terrain's space.
    points: Vec<Vec3>,
    /// As last built; the entity's own differs when a system wrote it.
    data: TunnelData,
    /// Every cell it needs open, and those of them that it opened.
    cells: Vec<(u32, u32)>,
    opened: Vec<(u32, u32)>,
    /// In the terrain's space.
    shelters: Vec<Shelter>,
    mesh: u32,
    /// The materials made for it, freed with it.
    own_materials: Vec<u32>,
    /// What it wears: 0 for the engine's concrete.
    given: [u32; 3],
    collider: bool,
}

/// The world's tunnels (a resource, made with the first).
#[derive(Debug, Default)]
pub struct Tunnels {
    built: Vec<Built>,
}

impl Tunnels {
    /// The insides of every tunnel, in the world's space.
    pub fn shelters<'a>(&'a self, world: &'a World) -> impl Iterator<Item = Shelter> + 'a {
        self.built.iter().flat_map(|tunnel| {
            let origin = world_transform(world, tunnel.terrain).map(|t| t.translation);
            origin.into_iter().flat_map(|origin| {
                tunnel.shelters.iter().map(move |s| Shelter {
                    a: s.a + origin,
                    b: s.b + origin,
                    ..*s
                })
            })
        })
    }

    /// Gives up the cells `built` opened: those another tunnel needs become its to fill, and
    /// the rest are answered.
    fn hand_over(&mut self, terrain: Entity, opened: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
        let mut left = opened;
        for other in self.built.iter_mut().filter(|t| t.terrain == terrain) {
            left.retain(|cell| {
                let needed = other.cells.contains(cell);
                if needed {
                    other.opened.push(*cell);
                }
                !needed
            });
        }
        left
    }
}

fn data_of(plan: &TunnelPlan, radius: f32) -> TunnelData {
    TunnelData {
        radius,
        height: tunnel::height(radius),
        length: plan.length,
        openings: plan.openings,
    }
}

/// The plan's mesh as a runtime mesh: a submesh to each material slot.
fn mesh_data(mesh: TunnelMesh) -> RuntimeMeshData {
    slotted_mesh(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices)
}

/// A runtime mesh whose triangles are kept by material slot.
pub(crate) fn slotted_mesh(
    positions: &[Vec3],
    normals: &[Vec3],
    uvs: &[ackee_core::math::Vec2],
    slots: &[Vec<u32>],
) -> RuntimeMeshData {
    let mut indices = Vec::new();
    let mut submeshes = Vec::new();
    for (slot, run) in slots.iter().enumerate() {
        if !run.is_empty() {
            submeshes.push(RuntimeSubmesh {
                first_index: indices.len() as u32,
                index_count: run.len() as u32,
                material_slot: slot as u32,
            });
            indices.extend_from_slice(run);
        }
    }
    RuntimeMeshData {
        positions: positions.iter().map(|p| p.to_array()).collect(),
        normals: normals.iter().map(|n| n.to_array()).collect(),
        uvs: uvs.iter().map(|uv| uv.to_array()).collect(),
        colors: Vec::new(),
        indices,
        submeshes,
    }
}

/// Opens or fills cells of a terrain and notes it; which were not already so.
fn set_cells(
    world: &mut World,
    terrain: Entity,
    cells: &[(u32, u32)],
    hole: bool,
) -> Vec<(u32, u32)> {
    let Some(stream) = world.get_mut::<TerrainStream>(terrain) else {
        return Vec::new();
    };
    let (changed, flipped) = edit::set_hole_cells(&mut stream.0, cells, hole);
    note(world, terrain, &changed);
    flipped
}

/// Takes the trees and grass off cells of a terrain and notes it.
fn clear_cells(world: &mut World, terrain: Entity, cells: &[(u32, u32)]) {
    if let Some(stream) = world.get_mut::<TerrainStream>(terrain) {
        let changed = edit::clear_cells(&mut stream.0, cells);
        note(world, terrain, &changed);
    }
}

/// Concrete for the slots a game gave no material: the lining's, the floor's, the outside's.
fn concrete(slot: usize) -> AckeeMaterialDesc {
    let (shade, roughness) = [(0.42, 0.85), (0.16, 0.9), (0.5, 0.9)][slot];
    AckeeMaterialDesc {
        struct_size: size_of::<AckeeMaterialDesc>() as u32,
        base_color: AckeeColor {
            r: shade,
            g: shade,
            b: shade * 0.97,
            a: 1.0,
        },
        roughness,
        ..Default::default()
    }
}

pub(crate) fn terrain_tunnel_create(
    _: &mut HostState,
    world: &mut World,
    points: &[AckeeVec3],
    radius: f32,
    materials: &[u32],
    flags: u32,
) -> AckeeEntity {
    let allowed = points.iter().all(|p| may_edit(world, p.x, p.z));
    if points.len() > MAX_PATH_POINTS || !allowed {
        return AckeeEntity::default();
    }
    let terrains: Vec<Entity> = world
        .query_ref::<(Entity, &Terrain, &TerrainStream)>()
        .map(|(entity, _, _)| entity)
        .collect();
    for terrain in terrains {
        let Some(origin) = world_transform(world, terrain).map(|t| t.translation) else {
            continue;
        };
        let local: Vec<Vec3> = points
            .iter()
            .map(|p| {
                let (x, z) = ackee_terrain::local_xz(p.x, p.z, origin);
                Vec3::new(x as f32, p.y - origin.y, z as f32)
            })
            .collect();
        if let Some(entity) = build(world, terrain, local, radius, materials, flags) {
            return to_abi_entity(entity);
        }
    }
    AckeeEntity::default()
}

/// Builds a tunnel through `terrain` along points of its space.
fn build(
    world: &mut World,
    terrain: Entity,
    local: Vec<Vec3>,
    radius: f32,
    materials: &[u32],
    flags: u32,
) -> Option<Entity> {
    let origin = world_transform(world, terrain)?.translation;
    let stream = world.get_mut::<TerrainStream>(terrain)?;
    let plan = tunnel::plan(&mut stream.0, &local, radius)?;
    let data = data_of(&plan, radius);
    clear_cells(world, terrain, &plan.clear);
    let opened = set_cells(world, terrain, &plan.cells, true);
    let all = meshes(world);
    let mesh = all.add_mesh(mesh_data(plan.mesh));
    let mut own_materials = Vec::new();
    let worn: Vec<u32> = (0..3)
        .map(|slot| match materials.get(slot) {
            Some(&given) if given != 0 => given,
            _ => {
                let made = all.add_material(RuntimeMaterialSource::Params {
                    desc: concrete(slot),
                    texture: None,
                });
                own_materials.push(made);
                made
            }
        })
        .collect();
    let entity = world.spawn_bundle((
        ackee_scene::Transform::from_translation(origin + plan.anchor),
        ackee_scene::Name("Tunnel".into()),
        data,
    ));
    let collider = match flags & ACKEE_TUNNEL_NO_COLLIDER {
        0 => ACKEE_MESH_COLLIDER,
        _ => 0,
    };
    wear(world, entity, mesh, &worn, collider);
    let built = Built {
        entity,
        terrain,
        points: local,
        data,
        cells: plan.cells,
        opened,
        shelters: plan.shelters,
        mesh,
        own_materials,
        given: [0, 1, 2].map(|slot| materials.get(slot).copied().unwrap_or(0)),
        collider: collider != 0,
    };
    match world.resource_mut::<Tunnels>() {
        Some(tunnels) => tunnels.built.push(built),
        None => {
            world.insert_resource(Tunnels { built: vec![built] });
        }
    }
    Some(entity)
}

pub(crate) fn terrain_tunnel_remove(
    state: &mut HostState,
    world: &mut World,
    tunnel: AckeeEntity,
) -> bool {
    let entity = from_abi_entity(tunnel);
    let Some(tunnels) = world.resource_mut::<Tunnels>() else {
        return false;
    };
    let Some(index) = tunnels.built.iter().position(|t| t.entity == entity) else {
        return false;
    };
    let built = tunnels.built.remove(index);
    take_down(world, built);
    let _ = crate::api::despawn(state, world, tunnel);
    true
}

pub(crate) fn saved_material(world: &World, material: u32) -> Option<EditMaterialDesc> {
    let made = world
        .resource::<RuntimeMeshes>()?
        .materials
        .get(&material)?;
    Some(match &made.source {
        RuntimeMaterialSource::File(path) => EditMaterialDesc::File(path.clone()),
        RuntimeMaterialSource::Params { desc, texture } => EditMaterialDesc::Params {
            flags: desc.flags,
            base_color: [
                desc.base_color.r,
                desc.base_color.g,
                desc.base_color.b,
                desc.base_color.a,
            ],
            emissive: [desc.emissive.x, desc.emissive.y, desc.emissive.z],
            roughness: desc.roughness,
            metallic: desc.metallic,
            uv_scale: [desc.uv_scale.x, desc.uv_scale.y],
            texture: texture.clone(),
        },
    })
}

pub(crate) fn made_from(saved: &EditMaterialDesc) -> RuntimeMaterialSource {
    match saved {
        EditMaterialDesc::File(path) => RuntimeMaterialSource::File(path.clone()),
        EditMaterialDesc::Params {
            flags,
            base_color: [r, g, b, a],
            emissive,
            roughness,
            metallic,
            uv_scale,
            texture,
        } => RuntimeMaterialSource::Params {
            desc: AckeeMaterialDesc {
                struct_size: size_of::<AckeeMaterialDesc>() as u32,
                flags: *flags,
                base_color: AckeeColor {
                    r: *r,
                    g: *g,
                    b: *b,
                    a: *a,
                },
                emissive: AckeeVec3 {
                    x: emissive[0],
                    y: emissive[1],
                    z: emissive[2],
                },
                roughness: *roughness,
                metallic: *metallic,
                uv_scale: AckeeVec2 {
                    x: uv_scale[0],
                    y: uv_scale[1],
                },
            },
            texture: texture.clone(),
        },
    }
}

/// What a save keeps of the world's tunnels (ADR 0162). `id` names a terrain.
pub fn save_tunnels(world: &World, id: impl Fn(Entity) -> Option<u64>) -> Vec<TunnelEditDesc> {
    let Some(tunnels) = world.resource::<Tunnels>() else {
        return Vec::new();
    };
    (tunnels.built.iter())
        .filter(|built| world.is_alive(built.entity))
        .filter_map(|built| {
            Some(TunnelEditDesc {
                terrain: id(built.terrain)?,
                points: built.points.iter().map(|p| p.to_array()).collect(),
                radius: built.data.radius,
                opened: runs_of(built.opened.iter().map(|&(x, z)| (x as i32, z as i32))),
                materials: built.given.map(|m| saved_material(world, m)),
                collider: built.collider,
            })
        })
        .collect()
}

/// Builds a saved tunnel on `terrain`, whose ground has its openings already.
pub fn load_tunnel(world: &mut World, terrain: Entity, saved: &TunnelEditDesc) -> Option<Entity> {
    let points: Vec<Vec3> = saved.points.iter().copied().map(Vec3::from).collect();
    let all = meshes(world);
    let made: Vec<u32> = (saved.materials.iter())
        .map(|m| m.as_ref().map_or(0, |m| all.add_material(made_from(m))))
        .collect();
    let flags = match saved.collider {
        true => 0,
        false => ACKEE_TUNNEL_NO_COLLIDER,
    };
    let built = build(world, terrain, points, saved.radius, &made, flags);
    let given = made.into_iter().filter(|m| *m != 0);
    let Some(entity) = built else {
        let all = meshes(world);
        given.for_each(|m| {
            all.free_material(m);
        });
        return None;
    };
    let tunnel = world.resource_mut::<Tunnels>()?.built.last_mut()?;
    tunnel.own_materials.extend(given);
    // The ground came with them open: they are its to fill all the same.
    for &(x, z, count) in &saved.opened {
        for x in i64::from(x)..i64::from(x) + i64::from(count) {
            if let (Ok(x), Ok(z)) = (u32::try_from(x), u32::try_from(z))
                && tunnel.cells.contains(&(x, z))
                && !tunnel.opened.contains(&(x, z))
            {
                tunnel.opened.push((x, z));
            }
        }
    }
    Some(entity)
}

/// Despawns every tunnel, whose terrains are going.
pub fn clear_tunnels(world: &mut World) {
    for built in world
        .remove_resource::<Tunnels>()
        .map_or_else(Vec::new, |all| all.built)
    {
        let entity = built.entity;
        take_down(world, built);
        world.despawn(entity);
    }
}

/// Fills what a tunnel opened and frees its mesh and materials.
fn take_down(world: &mut World, built: Built) {
    crate::undress_runtime_mesh(world, built.entity);
    let fill = world
        .resource_mut::<Tunnels>()
        .map(|all| all.hand_over(built.terrain, built.opened))
        .unwrap_or_default();
    set_cells(world, built.terrain, &fill, false);
    if let Some(all) = world.resource_mut::<RuntimeMeshes>() {
        all.free_mesh(built.mesh);
        for material in built.own_materials {
            all.free_material(material);
        }
    }
}

/// The rule `terrain.tunnels`: takes down tunnels whose entity has gone, and builds again those
/// whose radius a system wrote.
pub fn update_tunnels(world: &mut World) {
    let Some(mut tunnels) = world.remove_resource::<Tunnels>() else {
        return;
    };
    // A terrain that has gone took its holes with it, and its tunnels have nothing to keep.
    let (kept, orphans): (Vec<Built>, Vec<Built>) = tunnels
        .built
        .drain(..)
        .partition(|t| world.get::<TerrainStream>(t.terrain).is_some());
    let (kept, gone): (Vec<Built>, Vec<Built>) =
        kept.into_iter().partition(|t| world.is_alive(t.entity));
    let rewritten: Vec<(usize, f32)> = kept
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let now = world.get::<TunnelData>(t.entity)?;
            (*now != t.data).then_some((i, now.radius))
        })
        .collect();
    tunnels.built = kept;
    world.insert_resource(tunnels);
    for built in gone.into_iter().chain(orphans) {
        take_down(world, built);
    }
    for (index, radius) in rewritten {
        rebuild(world, index, radius);
    }
}

/// Builds tunnel `index` again with `radius`, or puts its data back where no hill holds that.
fn rebuild(world: &mut World, index: usize, radius: f32) {
    let Some(built) = world.resource::<Tunnels>().map(|all| &all.built[index]) else {
        return;
    };
    let (entity, terrain, mesh) = (built.entity, built.terrain, built.mesh);
    let (mut data, points) = (built.data, built.points.clone());
    let plan = match radius == data.radius {
        true => None,
        false => world
            .get_mut::<TerrainStream>(terrain)
            .and_then(|stream| tunnel::plan(&mut stream.0, &points, radius)),
    };
    if let Some(plan) = plan {
        data = data_of(&plan, radius);
        let tunnels = world.resource_mut::<Tunnels>().expect("read above");
        let built = &mut tunnels.built[index];
        // Cells it no longer needs are another's to keep open, or to be filled.
        built.cells = plan.cells.clone();
        built.shelters = plan.shelters;
        built.data = data;
        let opened = std::mem::take(&mut built.opened);
        let fill = tunnels.hand_over(terrain, opened);
        set_cells(world, terrain, &fill, false);
        clear_cells(world, terrain, &plan.clear);
        let opened = set_cells(world, terrain, &plan.cells, true);
        if let Some(tunnels) = world.resource_mut::<Tunnels>() {
            tunnels.built[index].opened.extend(opened);
        }
        if let Some(entry) = meshes(world).meshes.get_mut(&mesh) {
            entry.set(mesh_data(plan.mesh));
        }
    }
    if let Some(slot) = world.get_mut::<TunnelData>(entity) {
        *slot = data;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_terrain::{terrain_is_hole_at, terrain_sample};
    use ackee_scene::Transform;
    use ackee_terrain::edit::{Clearing, Sculpt, SculptTool};
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, TerrainLayer, TerrainManifest, TerrainStreamer,
        TileData,
    };

    /// A flat 2 × 2 terrain, 1024 m across (2 m cells), its entity 10 m up, with a round hill
    /// 60 m high and 80 m to its foot over the middle.
    fn world_with_hill() -> World {
        let manifest = TerrainManifest::new((2, 2), vec![TerrainLayer::new("ground")]);
        let terrain = Terrain {
            asset: "/nowhere/test.terrain.ron".into(),
            world_size: 1024.0,
            height_scale: 100.0,
            layer: "terrain".into(),
            friction: 0.8,
            layer_friction: Vec::new(),
            load_radius: 2000.0,
            tile_budget: 16,
        };
        let mut stream = TerrainStreamer::new(
            &terrain.asset,
            manifest.clone(),
            terrain.layout(&manifest),
            StreamingSettings::default(),
        );
        for z in 0..2 {
            for x in 0..2 {
                stream.set_tile_override(x, z, std::sync::Arc::new(TileData::flat(0)));
            }
        }
        stream.update(&[StreamingRequest {
            position: Vec3::ZERO,
            reach: 2000.0,
            required: 2000.0,
        }]);
        edit::sculpt(
            &mut stream,
            &Sculpt {
                tool: SculptTool::Raise,
                center: (0.0, 0.0),
                radius: 80.0,
                hardness: 0.0,
                amount: 60.0,
                target: 0.0,
                noise_size: 1.0,
                seed: 0,
                clear: Clearing::default(),
            },
        );
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
            terrain,
            TerrainStream(stream),
        ));
        world
    }

    fn v3(x: f32, y: f32, z: f32) -> AckeeVec3 {
        AckeeVec3 { x, y, z }
    }

    fn create(world: &mut World, from: AckeeVec3, to: AckeeVec3, radius: f32) -> Option<Entity> {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let made = terrain_tunnel_create(&mut state, world, &[from, to], radius, &[], 0);
        (made != AckeeEntity::default()).then(|| from_abi_entity(made))
    }

    fn through(world: &mut World) -> Entity {
        create(world, v3(-120.0, 10.0, 0.0), v3(120.0, 10.0, 0.0), 5.0).expect("a hill")
    }

    fn holes(world: &World) -> u32 {
        let (_, stream) = world
            .query_ref::<(Entity, &TerrainStream)>()
            .next()
            .expect("the terrain");
        [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .filter_map(|&(x, z)| stream.0.tile_data(x, z))
            .flat_map(|tile| tile.hole_bits())
            .map(|b| b.count_ones())
            .sum()
    }

    #[test]
    fn a_tunnel_opens_the_hill_and_removing_it_closes_it_again() {
        let mut world = world_with_hill();
        let crest = terrain_sample(&world, 0.0, 0.0).unwrap().height;
        let tunnel = through(&mut world);
        let data = *world.get::<TunnelData>(tunnel).expect("queryable");
        assert_eq!((data.openings, data.height), (2, 7.5));
        assert!(holes(&world) > 0);
        assert_eq!(
            terrain_sample(&world, 0.0, 0.0).unwrap().height,
            crest,
            "the hill over it stands"
        );
        let all = world.resource::<RuntimeMeshes>().unwrap();
        assert_eq!((all.meshes.len(), all.materials.len()), (1, 3));
        let insides = world.resource::<Tunnels>().unwrap();
        assert!(
            insides
                .shelters(&world)
                .all(|s| (s.a.y - 10.0).abs() < 0.01)
        );

        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let id = to_abi_entity(tunnel);
        assert!(terrain_tunnel_remove(&mut state, &mut world, id));
        assert!(!terrain_tunnel_remove(&mut state, &mut world, id), "once");
        assert!(state.is_despawning(tunnel));
        assert_eq!(holes(&world), 0);
        let all = world.resource::<RuntimeMeshes>().unwrap();
        assert!(all.meshes.is_empty() && all.materials.is_empty());
    }

    #[test]
    fn a_despawned_tunnel_is_filled_by_the_rule_but_not_holes_that_were_there() {
        let mut world = world_with_hill();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        // On the hillside where the opening comes.
        assert!(crate::api_terraform::terrain_cut_holes(
            &mut state,
            &mut world,
            v3(-64.0, 0.0, 0.0),
            3.0
        ));
        let before = holes(&world);
        let tunnel = through(&mut world);
        assert!(holes(&world) > before);
        update_tunnels(&mut world);
        assert!(holes(&world) > before, "kept while its entity lives");
        world.despawn(tunnel);
        update_tunnels(&mut world);
        assert_eq!(holes(&world), before);
        assert!(terrain_is_hole_at(&mut state, &mut world, -64.0, 0.0));
    }

    #[test]
    fn tunnels_that_share_an_opening_keep_it_until_the_last_goes() {
        let mut world = world_with_hill();
        let first = through(&mut world);
        let alone = holes(&world);
        let second = through(&mut world);
        assert_eq!(holes(&world), alone, "the same cells");
        world.despawn(first);
        update_tunnels(&mut world);
        assert_eq!(holes(&world), alone, "the second still needs them");
        world.despawn(second);
        update_tunnels(&mut world);
        assert_eq!(holes(&world), 0);
    }

    #[test]
    fn writing_the_radius_builds_it_again() {
        let mut world = world_with_hill();
        let tunnel = through(&mut world);
        let narrow = holes(&world);
        world.get_mut::<TunnelData>(tunnel).unwrap().radius = 9.0;
        update_tunnels(&mut world);
        let data = *world.get::<TunnelData>(tunnel).unwrap();
        assert_eq!((data.radius, data.height), (9.0, 13.5));
        let wide = holes(&world);
        assert!(wide > narrow, "{wide} {narrow}");
        // Wider than the hill is high: refused, and the data says what stands.
        world.get_mut::<TunnelData>(tunnel).unwrap().radius = 90.0;
        update_tunnels(&mut world);
        assert_eq!(*world.get::<TunnelData>(tunnel).unwrap(), data);
        world.get_mut::<TunnelData>(tunnel).unwrap().radius = 5.0;
        update_tunnels(&mut world);
        assert_eq!(holes(&world), narrow);
        world.despawn(tunnel);
        update_tunnels(&mut world);
        assert_eq!(holes(&world), 0);
    }

    #[test]
    fn a_path_over_open_ground_makes_nothing() {
        let mut world = world_with_hill();
        assert!(
            create(
                &mut world,
                v3(-400.0, 10.0, 200.0),
                v3(400.0, 10.0, 200.0),
                5.0
            )
            .is_none()
        );
        assert_eq!(holes(&world), 0);
        assert!(world.resource::<RuntimeMeshes>().is_none());
    }
}
