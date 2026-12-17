//! Painted trees that fall: to bodies that run into them, and for the other machines of a
//! networked game.
//!
//! Which trees are down is [`TerrainTrees`], beside the tiles and never in them. Gameplay fells
//! trees through the scripting API (`ackee_script_host::fell_trees`); a foliage layer with
//! `fell` also falls to any body that brings enough momentum. Every fixed step, before the
//! terrain's colliders are brought up to date and the physics steps, [`update_trees`] looks a
//! step and a half ahead of every moving body: a tree it is about to touch and is heavy enough
//! for is felled there and then, so its collider is gone before the two meet and the solver
//! never sees the collision. What the body gives up is the layer's `loss`, as an impulse.
//!
//! **Networking.** The server decides. What it fells goes out as `wire::TREES` messages, and a
//! joining client is sent every tree that is down already, as lying. A client fells what a body
//! it predicts runs into by itself, or its own tank would stop at every tree for a round trip;
//! the server's word confirms each, and one it does not confirm stands again.
//!
//! **Saves** write the felled trees into the `terrain` section, and a load lays them down again.

use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World, WorldView};
use ackee_net::{LocalClient, NetEntityMap, NetId, NetRole, Owner, Predict, Replicated, wire};
use ackee_physics::{Physics, TreeCapsule};
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};
use ackee_scene::format::EntityDesc;
use ackee_scene::hierarchy::{Hierarchy, world_transform};
use ackee_terrain::felled::{Fall, TerrainTrees, from_list};
use ackee_terrain::{Terrain, TreeId};

use crate::terrain_streaming::TerrainStream;

/// How many steps ahead of a body its trees are felled: more than one, so that none is still
/// there for the step that would touch it.
const STEPS_AHEAD: f32 = 1.5;
/// The smallest share of a layer's momentum worth looking at: that of a tree a third its size.
const SMALLEST: f32 = 0.1;

/// Forgets which trees started to fall last frame, before anything of this one fells any.
pub fn begin_frame(world: &mut World) {
    for trees in world.query::<&mut TerrainTrees>() {
        if !trees.started().is_empty() {
            trees.begin_frame();
        }
    }
}

/// Moves falling trees along, and fells the ones a body is about to run into (see the module
/// docs). Part of [`crate::terrain_physics::update_terrain_colliders`].
pub fn update_trees(world: &mut (impl WorldView + Hierarchy)) {
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    let mut softest: Option<f32> = None;
    let mut terrains: Vec<Entity> = Vec::new();
    for (entity, _, _, trees) in
        world.query::<(Entity, &Terrain, &TerrainStream, &mut TerrainTrees)>()
    {
        trees.advance(step);
        if let Some(least) = trees.softest() {
            softest = Some(softest.map_or(least, |s| s.min(least)));
            terrains.push(entity);
        }
    }
    let Some(softest) = softest else {
        return;
    };
    let Some(bodies) = world
        .resource::<Physics>()
        .map(|physics| physics.moving_bodies(softest * SMALLEST))
        .filter(|bodies| !bodies.is_empty())
    else {
        return;
    };
    let decides = world
        .resource::<NetRole>()
        .is_none_or(|role| role.has_authority());
    let me = world.resource::<LocalClient>().map(|client| client.0);
    let ahead = step * STEPS_AHEAD;
    for terrain in terrains {
        let Some(origin) = world_transform(world, terrain).map(|t| t.translation) else {
            continue;
        };
        for body in &bodies {
            // A client speaks only for the bodies it simulates itself.
            let mine = || {
                world.get::<Replicated>(body.entity).is_some_and(|r| {
                    r.predict == Predict::Owner && me.is_some_and(|me| r.owner == Owner::Client(me))
                })
            };
            if !decides && !mine() {
                continue;
            }
            let hits = run_into(world, terrain, origin, body, ahead);
            for (tree, way, taken) in hits {
                let Some(trees) = world.get_mut::<TerrainTrees>(terrain) else {
                    break;
                };
                let heading = Fall::heading_of(way);
                let felled = match decides {
                    true => trees.fell(tree, heading, false),
                    false => trees.fell_predicted(tree, heading),
                };
                if felled && let Some(physics) = world.resource_mut::<Physics>() {
                    physics.apply_impulse(body.entity, -way * taken);
                }
            }
        }
    }
}

/// The trees a body is about to run into with the momentum to fell them, each with the way it
/// pushes them and the momentum they take.
fn run_into(
    world: &impl WorldView,
    terrain: Entity,
    origin: Vec3,
    body: &ackee_physics::MovingBody,
    ahead: f32,
) -> Vec<(TreeId, Vec3, f32)> {
    let (Some(placed), Some(stream), Some(trees), Some(physics)) = (
        world.get::<Terrain>(terrain),
        world.get::<TerrainStream>(terrain),
        world.get::<TerrainTrees>(terrain),
        world.resource::<Physics>(),
    ) else {
        return Vec::new();
    };
    let layout = placed.layout(stream.0.manifest());
    let middle = (body.min + body.max) * 0.5;
    let reach = (body.max - middle).length() + body.velocity.length() * ahead + 0.5;
    trees
        .near(&layout, &stream.0, origin, middle, reach)
        .into_iter()
        .filter_map(|tree| {
            let fell = trees.layer(tree.layer)?.fell?;
            let at = Vec3::new(
                tree.base.x,
                body.center.y.clamp(tree.base.y, tree.base.y + tree.height),
                tree.base.z,
            );
            let velocity = body.velocity_at(at);
            let momentum = body.mass * velocity.length();
            let trunk = TreeCapsule {
                base: tree.base,
                radius: tree.radius,
                height: tree.height,
            };
            if momentum <= fell.threshold(tree.scale)
                || !physics.will_touch_tree(body.entity, velocity, &trunk, ahead)
            {
                return None;
            }
            let way = velocity.normalize_or(Vec3::X);
            Some((tree.id, way, fell.taken(tree.scale).min(momentum)))
        })
        .collect()
}

/// The trees of a terrain that has none down yet, from its section's `felled` list.
pub fn lay_down(trees: &mut TerrainTrees, felled: &[u32]) {
    match from_list(felled) {
        Some(list) => {
            for (tree, heading) in list {
                trees.fell(tree, heading, true);
            }
        }
        None => ackee_core::log::warn!("a terrain's felled trees do not read; they stand"),
    }
}

/// What a save keeps: a terrain's felled trees, into its section.
pub fn capture(world: &World, entity: Entity, desc: &mut EntityDesc) {
    if let (Some(trees), Some(section)) = (world.get::<TerrainTrees>(entity), desc.terrain.as_mut())
    {
        section.felled = trees.to_list();
    }
}

/// Trees messages: the terrain's network id, whether they lie already, and each tile's trees,
/// at most [`wire::MAX_FELLED_TREES`] a message.
fn encode(id: NetId, lying: bool, trees: &[(TreeId, Fall)]) -> Vec<Vec<u8>> {
    trees
        .chunks(wire::MAX_FELLED_TREES)
        .map(|chunk| {
            let mut writer = BitWriter::new();
            writer.write_bits(u64::from(wire::TREES), 8);
            writer.write_bits(u64::from(id.0), 32);
            writer.write_bits(u64::from(lying), 1);
            for run in chunk.chunk_by(|(a, _), (b, _)| a.tile == b.tile) {
                let (x, z) = run[0].0.tile;
                writer.write_varint(u64::from(x));
                writer.write_varint(u64::from(z));
                writer.write_varint(run.len() as u64);
                // In index order, each as its step from the last: a byte or two.
                let mut last = 0;
                for (tree, fall) in run {
                    writer.write_varint(u64::from(tree.index - last));
                    writer.write_bits(u64::from(fall.heading), 8);
                    last = tree.index;
                }
            }
            // No tile has no trees: the end.
            writer.write_varint(0);
            writer.write_varint(0);
            writer.write_varint(0);
            writer.finish()
        })
        .collect()
}

type Felled = (NetId, bool, Vec<(TreeId, u8)>);

fn decode(bytes: &[u8]) -> Result<Felled, DecodeError> {
    let mut reader = BitReader::new(bytes);
    if reader.read_bits(8)? != u64::from(wire::TREES) {
        return Err(DecodeError::Invalid("not a trees message"));
    }
    let id = NetId(reader.read_bits(32)? as u32);
    let lying = reader.read_bits(1)? != 0;
    let mut words: Vec<u32> = Vec::new();
    let mut total = 0;
    let word = |value: u64| {
        u32::try_from(value).map_err(|_| DecodeError::Invalid("a number out of range"))
    };
    loop {
        let (x, z) = (word(reader.read_varint()?)?, word(reader.read_varint()?)?);
        let count = word(reader.read_varint()?)?;
        if count == 0 {
            break;
        }
        total += count as usize;
        if total > wire::MAX_FELLED_TREES {
            return Err(DecodeError::Invalid("too many trees"));
        }
        words.extend([x, z, count]);
        let mut index = 0u32;
        for _ in 0..count {
            index = index
                .checked_add(word(reader.read_varint()?)?)
                .filter(|index| *index < 1 << 24)
                .ok_or(DecodeError::Invalid("a tree out of range"))?;
            words.push(index << 8 | reader.read_bits(8)? as u32);
        }
    }
    let trees = from_list(&words).ok_or(DecodeError::Invalid("a tile out of range"))?;
    Ok((id, lying, trees))
}

/// On a server: the trees felled since the last send.
pub(crate) fn unsent_messages(world: &mut World) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (id, trees) in world.query::<(&NetId, &mut TerrainTrees)>() {
        let mut felled: Vec<(TreeId, Fall)> = trees
            .take_unsent()
            .into_iter()
            .filter_map(|tree| Some((tree, trees.fall(tree)?)))
            .collect();
        felled.sort_by_key(|(tree, _)| *tree);
        out.push((*id, encode(*id, false, &felled)));
    }
    out.sort_by_key(|(id, _)| *id);
    out.into_iter().flat_map(|(_, messages)| messages).collect()
}

/// Every felled tree, for a client that joins: lying, whenever they fell.
pub(crate) fn joined_messages(world: &World) -> Vec<Vec<u8>> {
    let mut terrains: Vec<(NetId, &TerrainTrees)> = world
        .query_ref::<(&NetId, &TerrainTrees)>()
        .map(|(id, trees)| (*id, trees))
        .collect();
    terrains.sort_by_key(|(id, _)| *id);
    terrains
        .into_iter()
        .flat_map(|(id, trees)| {
            let felled: Vec<(TreeId, Fall)> = trees.felled().collect();
            encode(id, true, &felled)
        })
        .collect()
}

/// On a client: a trees message from the server.
pub(crate) fn apply_message(world: &mut World, bytes: &[u8]) -> Result<(), DecodeError> {
    let (id, lying, felled) = decode(bytes)?;
    if let Some(terrain) = world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(world, id))
        && let Some(trees) = world.get_mut::<TerrainTrees>(terrain)
    {
        for (tree, heading) in felled {
            trees.fell(tree, heading, lying);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_terrain::felled::to_list;

    #[test]
    fn trees_messages_round_trip_in_three_bytes_a_tree() {
        let fall = |heading| Fall {
            heading,
            age: 0.0,
            predicted: false,
        };
        let trees: Vec<(TreeId, Fall)> = (0..1200u32)
            .map(|i| {
                let tree = TreeId {
                    tile: (3, 4 + i / 700),
                    index: (i % 700) * 7,
                };
                (tree, fall(i as u8))
            })
            .collect();
        let messages = encode(NetId(77), true, &trees);
        assert_eq!(messages.len(), 3);
        let bytes: usize = messages.iter().map(Vec::len).sum();
        assert!(bytes < 1200 * 3, "{bytes} bytes");
        let mut back = Vec::new();
        for message in &messages {
            assert!(wire::acceptable_from_server(message));
            let (id, lying, felled) = decode(message).unwrap();
            assert_eq!((id, lying), (NetId(77), true));
            back.extend(felled);
        }
        let sent: Vec<(TreeId, u8)> = trees.iter().map(|(t, f)| (*t, f.heading)).collect();
        assert_eq!(back, sent);
        for end in 0..messages[0].len() {
            let _ = decode(&messages[0][..end]);
        }
        assert_eq!(to_list(&trees).len(), 1200 + 2 * 3);
    }
}
