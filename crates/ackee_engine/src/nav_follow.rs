//! Navigation that follows a changing world (ADR 0162): where a scene's navigation section says
//! `follow_edits`, ground that is dug, raised, paved or holed, runtime meshes that come and go
//! with a collider (a tunnel, a road), and water that rises or drains have the tiles around them
//! baked again, without the game asking.
//!
//! A change waits until nothing near the end of a stroke has changed for [`QUIET`] frames, or
//! [`LONGEST`] have passed, so ground being sculpted is baked a few times and not every frame.

use std::collections::BTreeMap;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_nav::NavWorld;
use ackee_physics::{Collider, ColliderMesh, WaterBodyComponent};
use ackee_scene::Transform;
use ackee_scene::hierarchy::world_transform;
use ackee_script_host::RuntimeMeshOf;
use ackee_terrain::{CELL_RESOLUTION, TerrainStream, TileRect};

use crate::navigation::{NavigationSettings, area_names, is_static};

const QUIET: u32 = 10;
const LONGEST: u32 = 60;

type Box3 = (Vec3, Vec3);

/// A thing that is in the navigation: what it was when last looked at, and where.
type Seen<T> = BTreeMap<u64, (T, Box3)>;

/// What is waiting to be baked again, and what was there when last looked (a resource of a
/// world whose navigation follows it).
#[derive(Debug, Default)]
pub struct NavFollow {
    waiting: Vec<Box3>,
    quiet: u32,
    waited: u32,
    meshes: Seen<((u64, u64), Transform)>,
    water: Seen<i32>,
}

impl NavFollow {
    /// The world moved by `-delta`, and what was seen in it with it.
    pub(crate) fn shift_origin(&mut self, delta: Vec3) {
        let places = (self.waiting.iter_mut())
            .chain(self.meshes.values_mut().map(|(_, place)| place))
            .chain(self.water.values_mut().map(|(_, place)| place));
        for (low, high) in places {
            *low -= delta;
            *high -= delta;
        }
        for ((_, place), _) in self.meshes.values_mut() {
            place.translation -= delta;
        }
        for (level, _) in self.water.values_mut() {
            *level -= (delta.y * 10.0).round() as i32;
        }
    }

    fn add(&mut self, (mut min, mut max): Box3) {
        self.quiet = 0;
        // Boxes that touch are one, so no tile is baked twice for them.
        while let Some(at) = self
            .waiting
            .iter()
            .position(|(lo, hi)| lo.x <= max.x && hi.x >= min.x && lo.z <= max.z && hi.z >= min.z)
        {
            let (lo, hi) = self.waiting.swap_remove(at);
            (min, max) = (min.min(lo), max.max(hi));
        }
        self.waiting.push((min, max));
    }

    /// Has what differs between `self`'s things and `now` baked again.
    fn compare<T: PartialEq>(&mut self, was: &Seen<T>, now: &Seen<T>) {
        for (key, (state, place)) in now {
            match was.get(key) {
                Some((old, _)) if old == state => {}
                Some((_, left)) => {
                    self.add(*left);
                    self.add(*place);
                }
                None => self.add(*place),
            }
        }
        for (key, (_, left)) in was {
            if !now.contains_key(key) {
                self.add(*left);
            }
        }
    }
}

fn bounds_of(points: impl Iterator<Item = Vec3>) -> Box3 {
    points.fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(p), hi.max(p)),
    )
}

/// The runtime meshes that stand still and can be stood on.
fn meshes(world: &World, was: &Seen<((u64, u64), Transform)>) -> Seen<((u64, u64), Transform)> {
    world
        .query_ref::<(Entity, &RuntimeMeshOf, &Collider)>()
        .filter_map(|(entity, worn, _)| Some((entity, worn.dressed?)))
        .filter(|(entity, _)| is_static(world, *entity))
        .filter_map(|(entity, dressed)| {
            let place = world_transform(world, entity)?;
            let state = (dressed, place);
            let key = entity.to_bits();
            let bounds = match was.get(&key) {
                Some((old, bounds)) if *old == state => *bounds,
                _ => bounds_of(
                    world
                        .get::<ColliderMesh>(entity)?
                        .0
                        .vertices
                        .iter()
                        .map(|&p| place.translation + place.rotation * (p * place.scale)),
                ),
            };
            Some((key, (state, bounds)))
        })
        .collect()
}

/// The bodies of water with a shore, by their level in tenths of a metre.
fn water(world: &World) -> Seen<i32> {
    world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter_map(|(entity, water)| {
            let (lo, hi) = water.body.bounds()?;
            let at = world_transform(world, entity)?.translation;
            let bounds = (
                at + Vec3::new(lo[0], 0.0, lo[1]),
                at + Vec3::new(hi[0], 0.0, hi[1]),
            );
            let level = ((at.y + water.body.level) * 10.0).round() as i32;
            Some((entity.to_bits(), (level, bounds)))
        })
        .collect()
}

/// Starts following the world as it is, which is what was just baked, or stops.
pub(crate) fn start(world: &mut World) {
    world.remove_resource::<NavFollow>();
    let Some(settings) = world.resource::<NavigationSettings>() else {
        return;
    };
    if !settings.0.follow_edits {
        return;
    }
    let paints_water = area_names(&settings.0).iter().any(|name| name == "water");
    let follow = NavFollow {
        meshes: meshes(world, &Seen::new()),
        water: match paints_water {
            true => water(world),
            false => Seen::new(),
        },
        ..Default::default()
    };
    world.insert_resource(follow);
}

/// Notes ground that changed: tiles of `terrain`, and the vertices of each.
pub(crate) fn ground_changed(
    world: &mut World,
    terrain: Entity,
    tiles: impl Iterator<Item = ((u32, u32), TileRect)>,
) {
    if world.resource::<NavFollow>().is_none() {
        return;
    }
    let (Some(origin), Some(stream)) = (
        world_transform(world, terrain).map(|t| t.translation),
        world.get::<TerrainStream>(terrain),
    ) else {
        return;
    };
    let layout = *stream.0.layout();
    let cell = layout.cell_size();
    let [width, depth] = layout.extent();
    let corner = origin - Vec3::new(width * 0.5, 0.0, depth * 0.5);
    let at = |tile: (u32, u32), column: u32, row: u32| {
        let along = |tile: u32, i: u32| (tile * CELL_RESOLUTION + i) as f32 * cell;
        corner + Vec3::new(along(tile.0, column), 0.0, along(tile.1, row))
    };
    let boxes: Vec<Box3> = tiles
        .map(|(tile, rect)| {
            // A vertex shapes the cells on both sides of it.
            let out = Vec3::new(cell, 0.0, cell);
            (
                at(tile, rect.column, rect.row) - out,
                at(tile, rect.column + rect.width, rect.row + rect.height),
            )
        })
        .collect();
    if let Some(follow) = world.resource_mut::<NavFollow>() {
        boxes.into_iter().for_each(|b| follow.add(b));
    }
}

/// Asks for what changed to be baked again, once it has come to rest. Before
/// [`crate::navigation::serve_rebuilds`], in `PostUpdate`.
pub fn follow(world: &mut World) {
    let Some(mut follow) = world.remove_resource::<NavFollow>() else {
        return;
    };
    let now = meshes(world, &follow.meshes);
    let was = std::mem::replace(&mut follow.meshes, now.clone());
    follow.compare(&was, &now);
    let paints_water = world
        .resource::<NavigationSettings>()
        .is_some_and(|s| area_names(&s.0).iter().any(|name| name == "water"));
    if paints_water {
        let now = water(world);
        let was = std::mem::replace(&mut follow.water, now.clone());
        follow.compare(&was, &now);
    }
    if !follow.waiting.is_empty() {
        follow.quiet += 1;
        follow.waited += 1;
        if follow.quiet > QUIET || follow.waited > LONGEST {
            follow.waited = 0;
            let boxes = std::mem::take(&mut follow.waiting);
            if let Some(nav) = world.resource_mut::<NavWorld>() {
                let (floor, roof) = (
                    nav.data.settings.bounds_min.y,
                    nav.data.settings.bounds_max.y,
                );
                for (min, max) in boxes {
                    nav.request_rebuild(min.with_y(floor), max.with_y(roof));
                }
            }
        }
    }
    world.insert_resource(follow);
}
