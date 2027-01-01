//! ABI 1.62 engine functions (ADR 0162): roads and the junctions between them.
//!
//! Each is an entity, as a tunnel is: its data a query term, its geometry a runtime mesh
//! (ABI 1.54). The ground under it is levelled, where it asks for that, and is the game's from
//! then on: taking a road away does not put it back. The rule `world.roads` ([`update_roads`])
//! frees what a despawned one was made of.

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::world_edits::{EditMaterialDesc, JunctionEditDesc, RoadEditDesc, RoadEndDesc};
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;
use ackee_terrain::edit::{self, Clearing, PathFlatten, Sculpt, SculptTool};
use ackee_terrain::road::{self, RoadEnd, RoadMesh, RoadPoint, RoadShape, SectionPoint};

use crate::api::HostState;
use crate::api_ground::{Ground, may_edit};
use crate::api_meshes::{RuntimeMaterialSource, RuntimeMeshes, meshes, wear};
use crate::api_terraform::{MAX_PATH_POINTS, edit_terrains};
use crate::api_tunnels::{made_from, saved_material, slotted_mesh};
use crate::{from_abi_entity, to_abi_entity};

/// The most points across a road, the most material slots, and the most roads to a junction.
const MAX_SECTION: usize = 64;
const MAX_SLOTS: u32 = 32;
const MAX_ROADS: usize = 16;

/// A road's measures: the query term `"Road"` ([`AckeeRoadData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RoadData {
    pub length: f32,
    pub width: f32,
    pub raised: f32,
    pub grade: f32,
}

impl Component for RoadData {}

/// A junction's measures: the query term `"RoadJunction"` ([`AckeeRoadJunctionData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RoadJunctionData {
    pub reach: f32,
    pub roads: u32,
}

impl Component for RoadJunctionData {}

const _: () = {
    assert!(size_of::<RoadData>() == size_of::<AckeeRoadData>());
    assert!(std::mem::offset_of!(RoadData, grade) == std::mem::offset_of!(AckeeRoadData, grade));
    assert!(size_of::<RoadJunctionData>() == size_of::<AckeeRoadJunctionData>());
};

/// What a road or a junction is made from, in the space of its entity.
#[derive(Debug, Clone)]
enum Plan {
    Road {
        points: Vec<RoadPoint>,
        shape: RoadShape,
        ends: [RoadEnd; 2],
    },
    Junction {
        ends: Vec<RoadEnd>,
        surface: u32,
        line: f32,
    },
}

#[derive(Debug)]
struct Built {
    entity: Entity,
    plan: Plan,
    mesh: u32,
    /// The materials made for it, freed with it.
    own_materials: Vec<u32>,
    /// What it was given, by slot; 0 for the engine's own.
    given: Vec<u32>,
    collider: bool,
    /// It is a network's, which builds it again itself.
    of_network: bool,
}

/// The world's roads and junctions, in the order they were built (a resource, made with the
/// first).
#[derive(Debug, Default)]
pub struct Roads {
    built: Vec<Built>,
}

/// An end moved by `by`.
pub(crate) fn moved(end: &RoadEnd, by: Vec3) -> RoadEnd {
    RoadEnd {
        middle: end.middle + by,
        heading: end.heading,
        edge: end.edge.iter().map(|p| *p + by).collect(),
        slots: end.slots.clone(),
    }
}

/// What a slot without a material looks like: paving, then concrete, then paint.
fn plain(slot: usize, paint: bool) -> AckeeMaterialDesc {
    let (shade, roughness) = match (slot, paint) {
        (0, _) => (0.07, 0.9),
        (2, true) => (0.8, 0.7),
        _ => (0.42, 0.88),
    };
    AckeeMaterialDesc {
        struct_size: size_of::<AckeeMaterialDesc>() as u32,
        base_color: AckeeColor {
            r: shade,
            g: shade,
            b: shade,
            a: 1.0,
        },
        roughness,
        ..Default::default()
    }
}

/// Spawns what was planned, at `anchor`, and keeps it. Its data is the caller's to add.
fn put(
    world: &mut World,
    name: &str,
    anchor: Vec3,
    mesh: &RoadMesh,
    plan: Plan,
    materials: &[u32],
    collider: bool,
) -> Entity {
    let paint = matches!(plan, Plan::Junction { .. });
    let all = meshes(world);
    let data = slotted_mesh(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices);
    let handle = all.add_mesh(data);
    let mut own_materials = Vec::new();
    let worn: Vec<u32> = (0..mesh.indices.len())
        .map(|slot| match materials.get(slot) {
            Some(&given) if given != 0 => given,
            _ => {
                let made = all.add_material(RuntimeMaterialSource::Params {
                    desc: plain(slot, paint),
                    texture: None,
                });
                own_materials.push(made);
                made
            }
        })
        .collect();
    let entity = world.spawn_bundle((
        ackee_scene::Transform::from_translation(anchor),
        ackee_scene::Name(name.into()),
    ));
    let flags = if collider { ACKEE_MESH_COLLIDER } else { 0 };
    wear(world, entity, handle, &worn, flags);
    if world.resource::<Roads>().is_none() {
        world.insert_resource(Roads::default());
    }
    let roads = world.resource_mut::<Roads>().expect("made above");
    roads.built.push(Built {
        entity,
        plan,
        mesh: handle,
        own_materials,
        given: materials.to_vec(),
        collider,
        of_network: false,
    });
    entity
}

/// The corners of a path, `margin` metres out.
fn around(points: impl Iterator<Item = Vec3>, margin: f32) -> (Vec3, Vec3) {
    let (lo, hi) = points.fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(p), hi.max(p)),
    );
    (lo - Vec3::splat(margin), hi + Vec3::splat(margin))
}

/// Metres past the points a road may reach: its bends and what stands beside it.
fn margin(points: &[RoadPoint], shape: &RoadShape) -> f32 {
    let longest = (points.windows(2))
        .map(|w| w[0].position.distance(w[1].position))
        .fold(0.0, f32::max);
    let wide = (shape.section.iter())
        .map(|p| p.offset.abs())
        .fold(0.0, f32::max);
    longest * 0.3 + wide + 8.0
}

/// Builds a road through points of the world on the ground as it is.
pub(crate) fn build(
    world: &mut World,
    points: &[RoadPoint],
    shape: RoadShape,
    materials: &[u32],
    collider: bool,
) -> Option<Entity> {
    let (lo, hi) = around(points.iter().map(|p| p.position), margin(points, &shape));
    let ground = Ground::between(world, lo, hi);
    let plan = match road::plan(points, &shape, |x, z| ground.height(x, z)) {
        Ok(plan) => plan,
        Err(error) => {
            ackee_core::log::warn!(%error, "a road cannot be built");
            return None;
        }
    };
    let anchor = plan.anchor;
    let kept = Plan::Road {
        points: (points.iter())
            .map(|p| RoadPoint {
                position: p.position - anchor,
                ..*p
            })
            .collect(),
        shape,
        ends: plan.ends.clone().map(|end| moved(&end, -anchor)),
    };
    let entity = put(world, "Road", anchor, &plan.mesh, kept, materials, collider);
    let _ = world.insert(
        entity,
        RoadData {
            length: plan.length,
            width: plan.width,
            raised: plan.raised,
            grade: plan.grade,
        },
    );
    Some(entity)
}

/// Levels the ground a road lies on, `shoulder` metres past its sides.
pub(crate) fn level_bed(
    world: &mut World,
    points: &[RoadPoint],
    shape: &RoadShape,
    shoulder: f32,
    falloff: f32,
) {
    let (lo, hi) = around(points.iter().map(|p| p.position), margin(points, shape));
    let ground = Ground::between(world, lo, hi);
    let beds = road::beds(points, shape, |x, z| ground.height(x, z));
    let (first, last) = (shape.section[0], shape.section[shape.section.len() - 1]);
    let width = 2.0 * (first.offset.abs().max(last.offset.abs()) + shoulder);
    for bed in beds {
        edit_terrains(world, |stream, origin| {
            let points = (bed.iter())
                .map(|p| {
                    let (x, z) = ackee_terrain::local_xz(p.x, p.z, origin);
                    Vec3::new(x as f32, p.y - origin.y, z as f32)
                })
                .collect();
            edit::flatten_path(
                stream,
                &PathFlatten {
                    points,
                    width,
                    falloff,
                    clear: Clearing {
                        trees: true,
                        grass: true,
                    },
                },
            )
        });
    }
}

pub(crate) fn road_build(
    _: &mut HostState,
    world: &mut World,
    points: &[AckeeRoadPoint],
    section: &[AckeeRoadSectionPoint],
    materials: &[u32],
    desc: AckeeRoadDesc,
) -> AckeeEntity {
    let numbers = [
        desc.deck,
        desc.bridge_above,
        desc.buried_below,
        desc.support_spacing,
        desc.support_width,
        desc.shoulder,
        desc.falloff,
    ];
    let sound = numbers.iter().all(|n| n.is_finite() && *n >= 0.0)
        && points.len() <= MAX_PATH_POINTS
        && section.len() <= MAX_SECTION
        && desc.structure_slot < MAX_SLOTS
        && section.iter().all(|p| p.slot < MAX_SLOTS)
        && (points.iter()).all(|p| {
            Vec3::new(p.position.x, p.position.y, p.position.z).is_finite()
                && p.bank.is_finite()
                && may_edit(world, p.position.x, p.position.z)
        });
    if !sound {
        return AckeeEntity::default();
    }
    let points: Vec<RoadPoint> = (points.iter())
        .map(|p| RoadPoint {
            position: Vec3::new(p.position.x, p.position.y, p.position.z),
            bank: p.bank,
        })
        .collect();
    let shape = RoadShape {
        section: (section.iter())
            .map(|p| SectionPoint {
                offset: p.offset,
                height: p.height,
                slot: p.slot,
            })
            .collect(),
        structure: desc.structure_slot,
        deck: desc.deck,
        bridge_above: desc.bridge_above,
        buried_below: desc.buried_below,
        // Closer together than they are wide, they would be a wall.
        support_spacing: match desc.support_spacing > 0.0 {
            true => desc.support_spacing.max(desc.support_width).max(0.5),
            false => 0.0,
        },
        support_width: desc.support_width,
    };
    // A road that cannot be built must not leave its bed behind.
    if let Err(error) = road::plan(&points, &shape, |_, _| None) {
        ackee_core::log::warn!(%error, "a road cannot be built");
        return AckeeEntity::default();
    }
    if desc.flags & ACKEE_ROAD_LEVEL_GROUND != 0 {
        level_bed(world, &points, &shape, desc.shoulder, desc.falloff);
    }
    let collider = desc.flags & ACKEE_ROAD_NO_COLLIDER == 0;
    build(world, &points, shape, materials, collider).map_or_else(Default::default, to_abi_entity)
}

/// Builds a junction between ends in the world.
pub(crate) fn join(
    world: &mut World,
    ends: Vec<RoadEnd>,
    surface: u32,
    line: f32,
    materials: &[u32],
    collider: bool,
) -> Option<Entity> {
    let (lo, hi) = around(ends.iter().flat_map(|e| e.edge.iter().copied()), 8.0);
    let ground = Ground::between(world, lo, hi);
    let plan = road::junction(&ends, surface, line, |x, z| ground.height(x, z))?;
    let data = RoadJunctionData {
        reach: plan.reach,
        roads: ends.len() as u32,
    };
    let kept = Plan::Junction {
        ends: (ends.iter()).map(|end| moved(end, -plan.anchor)).collect(),
        surface,
        line,
    };
    let entity = put(
        world,
        "Junction",
        plan.anchor,
        &plan.mesh,
        kept,
        materials,
        collider,
    );
    let _ = world.insert(entity, data);
    Some(entity)
}

/// The end of each road nearest the others: of every end of the first as the place they meet,
/// the one the rest come closest to.
fn meeting(roads: &[[RoadEnd; 2]]) -> Vec<RoadEnd> {
    let nearest = |road: &[RoadEnd; 2], to: Vec3| {
        let [a, b] = [0, 1].map(|i| road[i].middle.distance_squared(to));
        if a <= b { (0, a) } else { (1, b) }
    };
    let total = |start: usize| -> f32 {
        let at = roads[0][start].middle;
        roads[1..].iter().map(|road| nearest(road, at).1).sum()
    };
    let start = usize::from(total(1) < total(0));
    let at = roads[0][start].middle;
    std::iter::once(roads[0][start].clone())
        .chain((roads[1..].iter()).map(|road| road[nearest(road, at).0].clone()))
        .collect()
}

/// Levels the ground a junction lies on. False where the ends make none.
pub(crate) fn level_junction(world: &mut World, ends: &[RoadEnd], surface: u32) -> bool {
    let Some(plan) = road::junction(ends, surface, 0.0, |_, _| None) else {
        return false;
    };
    let lowest = (ends.iter().flat_map(|e| &e.edge))
        .map(|p| p.y)
        .fold(f32::INFINITY, f32::min);
    let radius = plan.reach * 1.25 + 2.0;
    edit_terrains(world, |stream, origin| {
        edit::sculpt(
            stream,
            &Sculpt {
                tool: SculptTool::Flatten,
                center: ackee_terrain::local_xz(plan.anchor.x, plan.anchor.z, origin),
                radius,
                hardness: (plan.reach + 1.0) / radius,
                amount: 1.0,
                target: lowest - 0.1 - origin.y,
                noise_size: 1.0,
                seed: 0,
                clear: Clearing {
                    trees: true,
                    grass: true,
                },
            },
        )
    });
    true
}

/// Has the road or junction built last be a network's.
pub(crate) fn for_network(world: &mut World) {
    if let Some(built) = (world.resource_mut::<Roads>()).and_then(|all| all.built.last_mut()) {
        built.of_network = true;
    }
}

pub(crate) fn road_junction_build(
    _: &mut HostState,
    world: &mut World,
    roads: &[AckeeEntity],
    materials: &[u32],
    surface_slot: u32,
    line_width: f32,
    flags: u32,
) -> AckeeEntity {
    if !(2..=MAX_ROADS).contains(&roads.len()) || !line_width.is_finite() || line_width < 0.0 {
        return AckeeEntity::default();
    }
    let mut arms: Vec<[RoadEnd; 2]> = Vec::new();
    for (i, road) in roads.iter().enumerate() {
        let entity = from_abi_entity(*road);
        let twice = roads[..i].iter().any(|r| from_abi_entity(*r) == entity);
        let found = world.resource::<Roads>().and_then(|all| {
            let built = all.built.iter().find(|b| b.entity == entity)?;
            let Plan::Road { ends, .. } = &built.plan else {
                return None;
            };
            let at = world_transform(world, entity)?.translation;
            Some(ends.clone().map(|end| moved(&end, at)))
        });
        match found {
            Some(ends) if !twice => arms.push(ends),
            _ => return AckeeEntity::default(),
        }
    }
    let ends = meeting(&arms);
    let collider = flags & ACKEE_ROAD_NO_COLLIDER == 0;
    if flags & ACKEE_ROAD_LEVEL_GROUND != 0 && !level_junction(world, &ends, surface_slot) {
        return AckeeEntity::default();
    }
    join(world, ends, surface_slot, line_width, materials, collider)
        .map_or_else(Default::default, to_abi_entity)
}

/// Frees what a road was made of.
fn take_down(world: &mut World, built: Built) {
    crate::undress_runtime_mesh(world, built.entity);
    if let Some(all) = world.resource_mut::<RuntimeMeshes>() {
        all.free_mesh(built.mesh);
        for material in built.own_materials {
            all.free_material(material);
        }
    }
}

/// A road's line `offset` metres to the right of its middle, on its surface, in the world.
pub(crate) fn road_line(world: &World, road: Entity, offset: f32) -> Option<Vec<Vec3>> {
    let built = (world.resource::<Roads>()?.built.iter()).find(|b| b.entity == road)?;
    let Plan::Road { points, shape, .. } = &built.plan else {
        return None;
    };
    let at = world_transform(world, road)?.translation;
    let line = surface_line(points, shape, offset);
    Some(line.into_iter().map(|p| p + at).collect())
}

/// The line `offset` metres to the right of a road's middle, on its surface.
pub(crate) fn surface_line(points: &[RoadPoint], shape: &RoadShape, offset: f32) -> Vec<Vec3> {
    // The surface there, between the section's points on either side.
    let height = (shape.section.windows(2))
        .find(|w| (w[0].offset..=w[1].offset).contains(&offset))
        .map_or(0.0, |w| {
            let wide = (w[1].offset - w[0].offset).max(1e-6);
            w[0].height + (w[1].height - w[0].height) * (offset - w[0].offset) / wide
        });
    road::line(points, offset, height)
}

/// Where a road comes into a junction by this end: its middle, its way in, and half its width.
pub(crate) fn mouth(end: &RoadEnd) -> (Vec3, Vec3, f32) {
    let half = (end.edge.iter())
        .map(|p| p.distance(end.middle))
        .fold(0.0, f32::max);
    (end.middle, end.heading, half)
}

/// Where each road of a junction comes into it: its middle, its way in, and half its width.
pub(crate) fn junction_mouths(world: &World, junction: Entity) -> Option<Vec<(Vec3, Vec3, f32)>> {
    let built = (world.resource::<Roads>()?.built.iter()).find(|b| b.entity == junction)?;
    let Plan::Junction { ends, .. } = &built.plan else {
        return None;
    };
    let at = world_transform(world, junction)?.translation;
    let mouths = ends.iter().map(mouth);
    Some(mouths.map(|(m, h, half)| (m + at, h, half)).collect())
}

/// Where [`save_roads`] writes a road, or a junction (true): its place in the list.
pub(crate) fn saved_place(world: &World, entity: Entity) -> Option<(bool, u32)> {
    let built = &world.resource::<Roads>()?.built;
    let junction = |b: &Built| matches!(b.plan, Plan::Junction { .. });
    let at = (built.iter()).position(|b| b.entity == entity && !b.of_network)?;
    let kind = junction(&built[at]);
    let before = (built[..at].iter())
        .filter(|b| junction(b) == kind && !b.of_network)
        .count();
    Some((kind, before as u32))
}

/// The rule `world.roads`: frees the meshes and materials of roads whose entity has gone.
pub fn update_roads(world: &mut World) {
    let Some(roads) = world.resource::<Roads>() else {
        return;
    };
    if roads.built.iter().all(|b| world.is_alive(b.entity)) {
        return;
    }
    let all = world.remove_resource::<Roads>().expect("read above");
    let (kept, gone): (Vec<Built>, Vec<Built>) =
        (all.built.into_iter()).partition(|b| world.is_alive(b.entity));
    world.insert_resource(Roads { built: kept });
    for built in gone {
        take_down(world, built);
    }
}

/// Despawns every road and junction, whose scene is going.
pub fn clear_roads(world: &mut World) {
    for built in world
        .remove_resource::<Roads>()
        .map_or_else(Vec::new, |all| all.built)
    {
        let entity = built.entity;
        take_down(world, built);
        world.despawn(entity);
    }
}

fn end_desc(end: &RoadEnd) -> RoadEndDesc {
    RoadEndDesc {
        middle: end.middle.to_array(),
        heading: end.heading.to_array(),
        edge: end.edge.iter().map(|p| p.to_array()).collect(),
        slots: end.slots.clone(),
    }
}

/// What a save keeps of the world's roads and junctions (ADR 0162).
pub fn save_roads(world: &World) -> (Vec<RoadEditDesc>, Vec<JunctionEditDesc>) {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let (mut roads, mut junctions) = (Vec::new(), Vec::new());
    let all = world.resource::<Roads>().map_or(&[][..], |all| &all.built);
    for built in all.iter().filter(|b| !b.of_network) {
        let Some(at) = world_transform(world, built.entity) else {
            continue;
        };
        let at = origin.absolute(at.translation);
        let materials = (built.given.iter())
            .map(|m| saved_material(world, *m))
            .collect();
        match &built.plan {
            Plan::Road { points, shape, .. } => roads.push(RoadEditDesc {
                at,
                points: (points.iter())
                    .map(|p| [p.position.x, p.position.y, p.position.z, p.bank])
                    .collect(),
                section: (shape.section.iter())
                    .map(|p| (p.offset, p.height, p.slot))
                    .collect(),
                structure: shape.structure,
                deck: shape.deck,
                bridge_above: shape.bridge_above,
                buried_below: shape.buried_below,
                support_spacing: shape.support_spacing,
                support_width: shape.support_width,
                materials,
                collider: built.collider,
            }),
            Plan::Junction {
                ends,
                surface,
                line,
            } => junctions.push(JunctionEditDesc {
                at,
                ends: ends.iter().map(end_desc).collect(),
                surface: *surface,
                line: *line,
                materials,
                collider: built.collider,
            }),
        }
    }
    (roads, junctions)
}

/// Makes saved materials, has `build` build with them, and gives them to what it built.
fn with_materials(
    world: &mut World,
    saved: &[Option<EditMaterialDesc>],
    build: impl FnOnce(&mut World, &[u32]) -> Option<Entity>,
) -> Option<Entity> {
    let all = meshes(world);
    let made: Vec<u32> = (saved.iter())
        .map(|m| m.as_ref().map_or(0, |m| all.add_material(made_from(m))))
        .collect();
    let built = build(world, &made);
    let given = made.into_iter().filter(|m| *m != 0);
    if built.is_some() {
        let roads = world.resource_mut::<Roads>()?;
        roads.built.last_mut()?.own_materials.extend(given);
    } else {
        let all = meshes(world);
        given.for_each(|m| {
            all.free_material(m);
        });
    }
    built
}

/// Builds a saved road on ground that has its bed already.
pub fn load_road(world: &mut World, saved: &RoadEditDesc) -> Option<Entity> {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let at = origin.local(saved.at);
    let points: Vec<RoadPoint> = (saved.points.iter())
        .map(|&[x, y, z, bank]| RoadPoint {
            position: at + Vec3::new(x, y, z),
            bank,
        })
        .collect();
    let shape = RoadShape {
        section: (saved.section.iter())
            .map(|&(offset, height, slot)| SectionPoint {
                offset,
                height,
                slot: slot.min(MAX_SLOTS - 1),
            })
            .collect(),
        structure: saved.structure.min(MAX_SLOTS - 1),
        deck: saved.deck,
        bridge_above: saved.bridge_above,
        buried_below: saved.buried_below,
        support_spacing: saved.support_spacing,
        support_width: saved.support_width,
    };
    with_materials(world, &saved.materials, |world, made| {
        build(world, &points, shape, made, saved.collider)
    })
}

/// Builds a saved junction.
pub fn load_junction(world: &mut World, saved: &JunctionEditDesc) -> Option<Entity> {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let at = origin.local(saved.at);
    // An end that does not add up is a damaged file's.
    let sound = (saved.ends.iter()).all(|e| e.edge.len() >= 2 && e.slots.len() + 1 == e.edge.len());
    if !sound {
        return None;
    }
    let ends = (saved.ends.iter())
        .map(|end| RoadEnd {
            middle: at + Vec3::from(end.middle),
            heading: Vec3::from(end.heading),
            edge: end.edge.iter().map(|p| at + Vec3::from(*p)).collect(),
            slots: end.slots.clone(),
        })
        .collect();
    with_materials(world, &saved.materials, |world, made| {
        join(world, ends, saved.surface, saved.line, made, saved.collider)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_ground::{survey, terrain_level_area, world_set_bounds};
    use crate::api_terraform::terrain_flatten_path;
    use crate::api_terrain::terrain_sample;
    use ackee_scene::Transform;
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, Terrain, TerrainLayer, TerrainManifest, TerrainStream,
        TerrainStreamer, TileData,
    };
    use std::sync::Arc;

    fn at(x: f32, y: f32, z: f32) -> AckeeVec3 {
        AckeeVec3 { x, y, z }
    }

    /// A terrain 1024 m across, flat at a world height of 30 m, its entity at 10; only the
    /// quarter in the -X -Z corner has streamed in.
    struct Game {
        world: World,
        host: crate::ScriptHost,
    }

    impl Game {
        fn new() -> Self {
            let manifest = TerrainManifest::new((2, 2), vec![TerrainLayer::new("grass")]);
            let terrain = Terrain {
                asset: "/nowhere/test.terrain.ron".into(),
                world_size: 1024.0,
                height_scale: 100.0,
                layer: "terrain".into(),
                friction: 0.8,
                layer_friction: Vec::new(),
                load_radius: 100.0,
                tile_budget: 16,
            };
            let mut stream = TerrainStreamer::new(
                &terrain.asset,
                manifest.clone(),
                terrain.layout(&manifest),
                StreamingSettings::default(),
            );
            for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                stream.set_tile_override(x, z, Arc::new(TileData::flat(13107)));
            }
            stream.update(&[StreamingRequest {
                position: Vec3::new(-400.0, 0.0, -400.0),
                reach: 100.0,
                required: 100.0,
            }]);
            let mut world = World::new();
            world.spawn_bundle((
                Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
                terrain,
                TerrainStream(stream),
            ));
            Self {
                world,
                host: crate::ScriptHost::new(),
            }
        }

        fn call<T>(&mut self, with: impl FnOnce(&mut HostState, &mut World) -> T) -> T {
            let mut state = HostState::new(&self.host);
            with(&mut state, &mut self.world)
        }

        fn road(&mut self, path: &[AckeeVec3], flags: u32) -> Option<Entity> {
            let points: Vec<AckeeRoadPoint> = (path.iter())
                .map(|&position| AckeeRoadPoint {
                    position,
                    bank: 0.0,
                })
                .collect();
            let section = [(-5.0, 0u32), (5.0, 0)].map(|(offset, slot)| AckeeRoadSectionPoint {
                offset,
                height: 0.0,
                slot,
            });
            let desc = AckeeRoadDesc {
                struct_size: size_of::<AckeeRoadDesc>() as u32,
                flags,
                structure_slot: 1,
                deck: 1.0,
                bridge_above: 3.0,
                buried_below: 8.0,
                support_spacing: 20.0,
                support_width: 1.0,
                shoulder: 2.0,
                falloff: 6.0,
            };
            let road =
                self.call(|state, world| road_build(state, world, &points, &section, &[], desc));
            (road != AckeeEntity::default()).then(|| from_abi_entity(road))
        }

        fn ground(&self, x: f32, z: f32) -> f32 {
            let here = Vec3::new(x, 0.0, z);
            Ground::between(&self.world, here, here)
                .height(x, z)
                .expect("ground")
        }

        fn look(&self, area: AckeeGroundArea) -> AckeeGroundReport {
            survey(&self.world, &area)
        }

        fn meshes(&self) -> usize {
            (self.world.resource::<RuntimeMeshes>()).map_or(0, |all| all.meshes.len())
        }
    }

    fn area(x: f32, z: f32, size: f32) -> AckeeGroundArea {
        AckeeGroundArea {
            struct_size: size_of::<AckeeGroundArea>() as u32,
            layer_mask: u32::MAX,
            center: at(x, 0.0, z),
            yaw: 0.4,
            size: AckeeVec2 { x: size, y: size },
            max_slope: 0.26,
            ..Default::default()
        }
    }

    #[test]
    fn a_road_beds_itself_where_nothing_has_streamed_in_and_frees_itself() {
        let mut game = Game::new();
        let path = [at(300.0, 32.0, 300.0), at(300.0, 32.0, 420.0)];
        assert!(terrain_sample(&game.world, 300.0, 360.0).is_none());
        let road = game.road(&path, ACKEE_ROAD_LEVEL_GROUND).expect("built");
        let data = *game.world.get::<RoadData>(road).unwrap();
        assert_eq!((data.width, data.raised), (10.0, 0.0));
        assert!((data.length - 120.0).abs() < 0.1);
        assert!((game.ground(300.0, 360.0) - 31.9).abs() < 0.05);
        assert!((game.ground(340.0, 360.0) - 30.0).abs() < 0.05);
        assert_eq!(game.meshes(), 1);
        update_roads(&mut game.world);
        assert_eq!(game.meshes(), 1, "a road that stands keeps its mesh");
        game.world.despawn(road);
        update_roads(&mut game.world);
        assert_eq!(game.meshes(), 0);
    }

    #[test]
    fn roads_meet_at_their_nearest_ends_and_come_back_from_a_save() {
        let mut game = Game::new();
        // One drawn towards the middle, two away from it.
        let east = game.road(&[at(-280.0, 30.2, -300.0), at(-200.0, 30.2, -300.0)], 0);
        let west = game.road(&[at(-400.0, 30.2, -300.0), at(-320.0, 30.2, -300.0)], 0);
        let south = game.road(&[at(-300.0, 30.2, -280.0), at(-300.0, 42.0, -200.0)], 0);
        let roads = [east, west, south].map(|road| to_abi_entity(road.expect("built")));
        let flags = ACKEE_ROAD_LEVEL_GROUND;
        let found =
            game.call(|state, world| road_junction_build(state, world, &roads, &[], 0, 0.3, flags));
        let junction = from_abi_entity(found);
        let data = *game.world.get::<RoadJunctionData>(junction).expect("built");
        assert_eq!(data.roads, 3);
        assert!((18.0..24.0).contains(&data.reach), "{}", data.reach);
        let middle = world_transform(&game.world, junction).unwrap().translation;
        assert!(
            middle.distance(Vec3::new(-300.0, 30.2, -296.0)) < 6.0,
            "{middle}"
        );
        assert!((game.ground(-300.0, -300.0) - 30.1).abs() < 0.05);
        let none = game.call(|state, world| {
            road_junction_build(state, world, &[roads[0], roads[0]], &[], 0, 0.3, 0)
        });
        assert_eq!(none, AckeeEntity::default(), "a road does not meet itself");

        let saved = save_roads(&game.world);
        assert_eq!((saved.0.len(), saved.1.len()), (3, 1));
        clear_roads(&mut game.world);
        assert_eq!(game.meshes(), 0);
        assert!(!game.world.is_alive(junction));
        for road in &saved.0 {
            load_road(&mut game.world, road).expect("built again");
        }
        for junction in &saved.1 {
            load_junction(&mut game.world, junction).expect("built again");
        }
        assert_eq!(save_roads(&game.world), saved);
    }

    #[test]
    fn ground_is_looked_over_and_levelled() {
        let mut game = Game::new();
        let flat = game.look(area(-300.0, -300.0, 30.0));
        assert_eq!(flat.flags, 0, "{flat:?}");
        assert!((flat.mean - 30.0).abs() < 0.01);
        assert_eq!(
            game.look(area(900.0, 0.0, 30.0)).flags,
            ACKEE_GROUND_OFF_TERRAIN
        );
        // A ramp of one in one and a half beside it.
        let ramp = [at(-300.0, 30.0, -300.0), at(-240.0, 70.0, -300.0)];
        game.call(|state, world| terrain_flatten_path(state, world, &ramp, 60.0, 4.0, 0));
        let steep = game.look(area(-270.0, -300.0, 30.0));
        assert_eq!(steep.flags, ACKEE_GROUND_STEEP, "{steep:?}");
        assert!(steep.slope > 0.5 && steep.highest - steep.lowest > 15.0);
        let here = area(-270.0, -300.0, 30.0);
        let done = game.call(|state, world| {
            terrain_level_area(
                state,
                world,
                here,
                steep.mean,
                20.0,
                ACKEE_TERRAIN_CLEAR_TREES,
            )
        });
        assert!(done);
        let level = game.look(here);
        assert_eq!(level.flags, 0, "{level:?}");
        assert!(level.highest - level.lowest < 0.05);
        // A hole in it.
        game.call(|state, world| {
            crate::api_terraform::terrain_cut_holes(state, world, at(-270.0, 0.0, -300.0), 5.0)
        });
        assert_eq!(game.look(here).flags, ACKEE_GROUND_HOLE);
    }

    #[test]
    fn nothing_changes_outside_the_bounds() {
        let mut game = Game::new();
        let (lo, hi) = (at(-400.0, 0.0, -400.0), at(-300.0, 0.0, -300.0));
        assert!(game.call(|state, world| world_set_bounds(state, world, lo, hi)));
        let strip = [at(-350.0, 20.0, -350.0), at(-250.0, 20.0, -350.0)];
        game.call(|state, world| terrain_flatten_path(state, world, &strip, 20.0, 4.0, 0));
        assert!((game.ground(-320.0, -350.0) - 20.0).abs() < 0.05);
        assert!((game.ground(-280.0, -350.0) - 30.0).abs() < 0.05);
        assert!(game.road(&strip, 0).is_none(), "it leaves the bounds");
        let out = game.look(area(-300.0, -380.0, 20.0));
        assert_eq!(out.flags, ACKEE_GROUND_OUT_OF_BOUNDS);
        // They grow.
        game.call(|state, world| world_set_bounds(state, world, lo, at(0.0, 0.0, 0.0)));
        assert!(game.road(&strip, 0).is_some());
        assert!(game.world.resource::<crate::WorldBounds>().is_some());
        game.call(|state, world| {
            world_set_bounds(state, world, at(0.0, 0.0, 0.0), at(0.0, 0.0, 0.0))
        });
        assert!(game.world.resource::<crate::WorldBounds>().is_none());
    }

    #[test]
    fn a_heightmap_is_laid_at_its_sea_level() {
        let mut game = Game::new();
        let dir = std::env::temp_dir().join(format!("ackee_heightmap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Dark on the left, bright on the right: RAW, 16 bits, 5 by 5.
        let bytes: Vec<u8> = (0..25u16)
            .flat_map(|i| ((i % 5) * 16383).to_le_bytes())
            .collect();
        std::fs::write(dir.join("slope.r16"), bytes).unwrap();
        game.world
            .insert_resource(ackee_scene::AssetRoot(dir.clone()));
        let desc = AckeeHeightmapDesc {
            struct_size: size_of::<AckeeHeightmapDesc>() as u32,
            center: at(-250.0, 40.0, -250.0),
            size: AckeeVec2 { x: 100.0, y: 100.0 },
            scale: 20.0,
            sea_level: 0.5,
            ..Default::default()
        };
        let lay = |game: &mut Game, path: &str| {
            game.call(|state, world| {
                crate::api_ground::terrain_import_heightmap(state, world, path, desc)
            })
        };
        assert!(lay(&mut game, "slope.r16"));
        assert!((game.ground(-250.0, -250.0) - 40.0).abs() < 0.1);
        assert!((game.ground(-290.0, -220.0) - 32.0).abs() < 0.1);
        assert!((game.ground(-210.0, -280.0) - 48.0).abs() < 0.1);
        assert!((game.ground(-250.0, -180.0) - 30.0).abs() < 0.1);
        assert!(!lay(&mut game, "missing.png"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
