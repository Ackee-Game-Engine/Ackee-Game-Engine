//! Painted trees that were felled.
//!
//! A tile's trees are data, and felling one changes none of it: which trees are down, which way
//! they lie and how far through their fall they are is a [`TerrainTrees`] component beside the
//! tiles, so the terrain hash two machines compare is the same before and after. A tree is
//! named by its tile and its place in that tile's list ([`TreeId`]), which every machine with
//! the same terrain agrees on, loaded or not.
//!
//! Felled is final, but for one case: a networked client fells what its own body runs into
//! before the server has said so ([`TerrainTrees::fell_predicted`]), and a tree the server
//! does not confirm stands again.

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::Component;

use crate::foliage::{FoliageInstance, FoliageLayer, place_tree};
use crate::{CELL_RESOLUTION, TerrainLayout, TerrainQuery, TerrainStreamer, TileSource};

/// Seconds a client waits for the server to confirm a tree it felled itself.
pub const PREDICTION_SECONDS: f32 = 2.0;
/// The trunk a layer without a collider is felled by: its radius and height, in metres.
pub const BARE_TRUNK: (f32, f32) = (0.15, 2.0);
/// One past the last tile column or row a list may name.
const MAX_TILE: u32 = 1 << 12;

/// A painted tree: its tile, and its place in the tile's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TreeId {
    pub tile: (u32, u32),
    pub index: u32,
}

/// How a tree lies, or is on its way down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fall {
    /// The way it falls, in 256ths of a turn from +X towards +Z.
    pub heading: u8,
    /// Seconds since it started to fall; infinite once it lies.
    pub age: f32,
    /// Felled here ahead of the server, which has not confirmed it yet.
    pub predicted: bool,
}

impl Fall {
    /// The heading nearest a direction's horizontal part; +X for one without any.
    pub fn heading_of(direction: Vec3) -> u8 {
        let turn = direction.z.atan2(direction.x) / TAU;
        (turn * 256.0).round().rem_euclid(256.0) as u8
    }

    /// The way it falls: a horizontal unit vector.
    pub fn direction(&self) -> Vec3 {
        let angle = f32::from(self.heading) / 256.0 * TAU;
        Vec3::new(angle.cos(), 0.0, angle.sin())
    }

    /// Whether it has come to rest.
    pub fn lies(&self) -> bool {
        self.age.is_infinite()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct FelledTile {
    /// Moved by every tree of the tile that falls or stands again, so what was built from the
    /// tile's trees (its collider, its instances) knows to build again.
    revision: u32,
    trees: BTreeMap<u32, Fall>,
}

/// A standing tree near a point ([`TerrainTrees::near`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeNear {
    pub id: TreeId,
    /// Its layer in the manifest's `trees`.
    pub layer: usize,
    /// Where it stands, in the world.
    pub base: Vec3,
    pub scale: f32,
    /// Its trunk: the layer's collider at the tree's scale, or [`BARE_TRUNK`].
    pub radius: f32,
    pub height: f32,
    /// From the point to the trunk's surface; zero inside it.
    pub distance: f32,
}

/// Which of a terrain's painted trees are down. On every terrain entity whose foliage loaded.
#[derive(Debug, Clone, Default)]
pub struct TerrainTrees {
    /// The manifest's tree layers (`None` where a file didn't load).
    layers: Vec<Option<FoliageLayer>>,
    tiles: BTreeMap<(u32, u32), FelledTile>,
    /// Trees still on their way down.
    falling: Vec<TreeId>,
    /// Trees that started to fall since [`TerrainTrees::begin_frame`].
    started: Vec<TreeId>,
    /// Trees felled since [`TerrainTrees::take_unsent`].
    unsent: Vec<TreeId>,
}

impl Component for TerrainTrees {}

impl TerrainTrees {
    pub fn new(layers: Vec<Option<FoliageLayer>>) -> Self {
        Self {
            layers,
            ..Self::default()
        }
    }

    /// The manifest's tree layer `index`, where it loaded.
    pub fn layer(&self, index: usize) -> Option<&FoliageLayer> {
        self.layers.get(index)?.as_ref()
    }

    /// How many tree layers the manifest names.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The least momentum that fells a tree of some layer, at scale 1; `None` where no layer
    /// falls to a body.
    pub fn softest(&self) -> Option<f32> {
        self.layers
            .iter()
            .flatten()
            .filter_map(|layer| layer.fell.map(|fell| fell.momentum))
            .reduce(f32::min)
    }

    /// Whether no tree was ever felled.
    pub fn is_untouched(&self) -> bool {
        self.tiles.is_empty()
    }

    /// How a tree lies or falls; `None` while it stands.
    pub fn fall(&self, tree: TreeId) -> Option<Fall> {
        self.tiles.get(&tree.tile)?.trees.get(&tree.index).copied()
    }

    /// How many of a tile's trees are down.
    pub fn felled_in(&self, tile: (u32, u32)) -> usize {
        self.tiles.get(&tile).map_or(0, |t| t.trees.len())
    }

    /// Moves whenever a tree of the tile falls or stands again. 0 for a tile nothing happened
    /// to.
    pub fn revision(&self, tile: (u32, u32)) -> u32 {
        self.tiles.get(&tile).map_or(0, |t| t.revision)
    }

    /// The felled trees of a tile, in index order.
    pub fn felled_of(&self, tile: (u32, u32)) -> impl Iterator<Item = (TreeId, Fall)> + '_ {
        self.tiles.get(&tile).into_iter().flat_map(move |felled| {
            felled
                .trees
                .iter()
                .map(move |(&index, &fall)| (TreeId { tile, index }, fall))
        })
    }

    /// Every felled tree, in tile and index order.
    pub fn felled(&self) -> impl Iterator<Item = (TreeId, Fall)> + '_ {
        self.tiles.keys().flat_map(|&tile| self.felled_of(tile))
    }

    /// Whether a tree of the tile is on its way down.
    pub fn is_falling_in(&self, tile: (u32, u32)) -> bool {
        self.falling.iter().any(|tree| tree.tile == tile)
    }

    /// Trees that started to fall this frame, in the order they did.
    pub fn started(&self) -> &[TreeId] {
        &self.started
    }

    /// Forgets which trees started to fall last frame.
    pub fn begin_frame(&mut self) {
        self.started.clear();
    }

    /// Trees felled since the last call, for a server to tell its clients of.
    pub fn take_unsent(&mut self) -> Vec<TreeId> {
        std::mem::take(&mut self.unsent)
    }

    /// Fells a tree along `heading`: on its way down, or already lying. False if it is down
    /// already; one felled ahead of the server's word ([`TerrainTrees::fell_predicted`]) is
    /// confirmed by it and takes the server's heading.
    pub fn fell(&mut self, tree: TreeId, heading: u8, lying: bool) -> bool {
        if let Some(fall) = self
            .tiles
            .get_mut(&tree.tile)
            .and_then(|tile| tile.trees.get_mut(&tree.index))
        {
            let confirmed = fall.predicted;
            fall.predicted = false;
            fall.heading = if confirmed { heading } else { fall.heading };
            return false;
        }
        self.put_down(
            tree,
            Fall {
                heading,
                age: if lying { f32::INFINITY } else { 0.0 },
                predicted: false,
            },
        );
        self.unsent.push(tree);
        true
    }

    /// Fells a tree on a client ahead of the server, which has [`PREDICTION_SECONDS`] to
    /// confirm it ([`TerrainTrees::fell`]) before it stands again. False if it is down already.
    pub fn fell_predicted(&mut self, tree: TreeId, heading: u8) -> bool {
        if self.fall(tree).is_some() {
            return false;
        }
        self.put_down(
            tree,
            Fall {
                heading,
                age: 0.0,
                predicted: true,
            },
        );
        true
    }

    fn put_down(&mut self, tree: TreeId, fall: Fall) {
        let tile = self.tiles.entry(tree.tile).or_default();
        tile.revision += 1;
        tile.trees.insert(tree.index, fall);
        if !fall.lies() {
            self.falling.push(tree);
            self.started.push(tree);
        }
    }

    /// Moves every falling tree along by `seconds`; a predicted one nobody confirmed stands
    /// again.
    pub fn advance(&mut self, seconds: f32) {
        if self.falling.is_empty() {
            return;
        }
        let tiles = &mut self.tiles;
        self.falling.retain(|tree| {
            let Some(tile) = tiles.get_mut(&tree.tile) else {
                return false;
            };
            let Some(fall) = tile.trees.get_mut(&tree.index) else {
                return false;
            };
            fall.age += seconds;
            if fall.predicted && fall.age > PREDICTION_SECONDS {
                tile.trees.remove(&tree.index);
                tile.revision += 1;
                return false;
            }
            if !fall.predicted && fall.age >= MAX_FALL_SECONDS {
                fall.age = f32::INFINITY;
                return false;
            }
            true
        });
    }

    /// The standing trees within `reach` metres of `center` (a trunk's surface to the point),
    /// nearest first, on tiles `stream` has loaded. `origin` is the terrain entity's place.
    pub fn near(
        &self,
        layout: &TerrainLayout,
        stream: &TerrainStreamer,
        origin: Vec3,
        center: Vec3,
        reach: f32,
    ) -> Vec<TreeNear> {
        let local = center - origin;
        let mut found = Vec::new();
        let cell = layout.cell_size();
        for (tx, tz) in stream.loaded_tiles() {
            let [min_x, min_z] = layout.tile_min(tx, tz);
            // The widest trunk of the layers decides how far off a base can be.
            let wide = reach + self.widest();
            let (x, z) = ((local.x - min_x) / cell, (local.z - min_z) / cell);
            let near = wide / cell;
            let side = CELL_RESOLUTION as f32;
            if x < -near || z < -near || x > side + near || z > side + near {
                continue;
            }
            let Some(tile) = stream.tile_data(tx, tz) else {
                continue;
            };
            for (index, tree) in tile.trees().iter().enumerate() {
                if (tree.column - x).abs() > near * tree.scale.max(1.0)
                    || (tree.row - z).abs() > near * tree.scale.max(1.0)
                {
                    continue;
                }
                let layer = usize::from(tree.layer);
                let id = TreeId {
                    tile: (tx, tz),
                    index: index as u32,
                };
                let (Some(kind), None) = (self.layer(layer), self.fall(id)) else {
                    continue;
                };
                let Some(placed) = place_tree(layout, tile, (tx, tz), id.index, kind) else {
                    continue;
                };
                let (radius, height) = trunk(kind);
                let (radius, height) = (radius * placed.scale, height * placed.scale);
                let base = origin + placed.position;
                let axis = Vec3::new(base.x, center.y.clamp(base.y, base.y + height), base.z);
                let distance = (center.distance(axis) - radius).max(0.0);
                if distance <= reach {
                    found.push(TreeNear {
                        id,
                        layer,
                        base,
                        scale: placed.scale,
                        radius,
                        height,
                        distance,
                    });
                }
            }
        }
        found.sort_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(&b.id)));
        found
    }

    /// The widest trunk at scale 1.
    fn widest(&self) -> f32 {
        self.layers
            .iter()
            .flatten()
            .map(|layer| trunk(layer).0)
            .fold(0.0, f32::max)
    }

    /// The felled trees as numbers, for a save and the wire: for each tile its column, its row
    /// and how many, then for each tree its index and its heading in one
    /// (`index << 8 | heading`). Trees still falling and lying are the same; predicted ones are
    /// left out.
    pub fn to_list(&self) -> Vec<u32> {
        let trees: Vec<(TreeId, Fall)> = self.felled().filter(|(_, f)| !f.predicted).collect();
        to_list(&trees)
    }
}

/// Seconds the slowest tree takes to fall.
const MAX_FALL_SECONDS: f32 = 2.5;

/// [`TerrainTrees::to_list`] of these trees, which are in tile order.
pub fn to_list(trees: &[(TreeId, Fall)]) -> Vec<u32> {
    let mut out = Vec::new();
    for run in trees.chunk_by(|(a, _), (b, _)| a.tile == b.tile) {
        let (x, z) = run[0].0.tile;
        out.extend([x, z, run.len() as u32]);
        out.extend(
            run.iter()
                .map(|(tree, fall)| tree.index << 8 | u32::from(fall.heading)),
        );
    }
    out
}

/// The trees and headings of a [`to_list`]; `None` for a list that is not one.
pub fn from_list(list: &[u32]) -> Option<Vec<(TreeId, u8)>> {
    let mut out = Vec::new();
    let mut rest = list;
    while let [x, z, count, tail @ ..] = rest {
        let count = *count as usize;
        if *x >= MAX_TILE || *z >= MAX_TILE || count > tail.len() {
            return None;
        }
        let (trees, after) = tail.split_at(count);
        out.extend(trees.iter().map(|&word| {
            let tree = TreeId {
                tile: (*x, *z),
                index: word >> 8,
            };
            (tree, word as u8)
        }));
        rest = after;
    }
    rest.is_empty().then_some(out)
}

/// A layer's trunk at scale 1: its radius and height.
pub fn trunk(layer: &FoliageLayer) -> (f32, f32) {
    layer.collider.map_or(BARE_TRUNK, |c| (c.radius, c.height))
}

/// Seconds a tree `height` metres tall takes to fall: a birch is down sooner than a fir.
pub fn fall_seconds(height: f32) -> f32 {
    1.5 + ((height - 4.0) / 16.0).clamp(0.0, 1.0) * (MAX_FALL_SECONDS - 1.5)
}

/// How far down a tree is, 0 upright to 1 at rest, `age` seconds into a fall that takes
/// `seconds`: slow to start, as anything that pivots on its foot, with one small bounce.
pub fn fall_share(age: f32, seconds: f32) -> f32 {
    /// The share of the time it takes to land; the rest is the bounce.
    const LANDS: f32 = 0.8;
    let t = (age / seconds).clamp(0.0, 1.0);
    if t < LANDS {
        (t / LANDS).powf(2.6)
    } else {
        1.0 - 0.035 * ((t - LANDS) / (1.0 - LANDS) * std::f32::consts::PI).sin()
    }
}

/// A felled tree's place and rotation: turned about its foot along its heading, down to the
/// ground where its top comes to lie (`source` gives the ground; level where it has none).
pub fn fallen_pose<S: TileSource>(
    query: &TerrainQuery<'_, S>,
    standing: &FoliageInstance,
    layer: &FoliageLayer,
    fall: &Fall,
) -> FoliageInstance {
    let height = trunk(layer).1.max(4.0) * standing.scale;
    let way = fall.direction();
    let foot = standing.position;
    let top = foot + way * height;
    let rise = query.height_at(top.x, top.z).map_or(0.0, |y| y - foot.y);
    // Along the ground, but for the few degrees its own boughs hold it off by.
    let rest = (std::f32::consts::FRAC_PI_2 - rise.atan2(height) - 0.05).clamp(0.6, 2.4);
    let angle = rest * fall_share(fall.age, fall_seconds(height));
    FoliageInstance {
        rotation: Quat::from_axis_angle(Vec3::Y.cross(way), angle) * standing.rotation,
        ..*standing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foliage::{FoliageCollider, FoliageFell};

    const A: TreeId = TreeId {
        tile: (0, 1),
        index: 7,
    };
    const B: TreeId = TreeId {
        tile: (2, 1),
        index: 300,
    };

    #[test]
    fn a_heading_is_the_direction_to_a_degree_or_so() {
        for step in 0..360 {
            let angle = (step as f32).to_radians();
            let direction = Vec3::new(angle.cos(), 0.4, angle.sin());
            let fall = Fall {
                heading: Fall::heading_of(direction),
                age: 0.0,
                predicted: false,
            };
            let flat = Vec3::new(direction.x, 0.0, direction.z).normalize();
            assert!(fall.direction().dot(flat) > 0.9998, "{step} degrees");
        }
        assert_eq!(Fall::heading_of(Vec3::ZERO), 0);
    }

    #[test]
    fn a_tree_falls_once_and_comes_to_rest() {
        let mut trees = TerrainTrees::default();
        assert!(trees.is_untouched() && trees.revision(A.tile) == 0);
        assert!(trees.fell(A, 64, false));
        assert!(!trees.fell(A, 10, false), "down already");
        assert_eq!(trees.fall(A).unwrap().heading, 64, "and lies as it fell");
        assert_eq!(trees.started(), [A]);
        assert!(trees.is_falling_in(A.tile) && !trees.is_falling_in(B.tile));
        let before = trees.revision(A.tile);
        assert!(before > 0);
        for _ in 0..200 {
            trees.advance(1.0 / 60.0);
        }
        assert!(trees.fall(A).unwrap().lies() && !trees.is_falling_in(A.tile));
        assert_eq!(trees.revision(A.tile), before, "the same trees stand");
        assert!(trees.fell(B, 3, true), "one that lies already never starts");
        assert_eq!(trees.started(), [A]);
        assert_eq!(trees.take_unsent(), [A, B]);
        assert!(trees.take_unsent().is_empty());
    }

    #[test]
    fn a_predicted_tree_stands_again_unless_it_is_confirmed() {
        let mut trees = TerrainTrees::default();
        assert!(trees.fell_predicted(A, 5) && trees.fell_predicted(B, 5));
        assert!(trees.to_list().is_empty() && trees.take_unsent().is_empty());
        trees.advance(0.5);
        assert!(!trees.fell(A, 9, false), "it is falling already");
        assert_eq!(trees.fall(A).unwrap().heading, 9, "the server's way");
        trees.advance(PREDICTION_SECONDS);
        assert!(trees.fall(A).is_some());
        assert!(trees.fall(B).is_none(), "nobody confirmed it");
    }

    #[test]
    fn the_list_round_trips_and_nonsense_is_refused() {
        let mut trees = TerrainTrees::default();
        trees.fell(B, 200, true);
        trees.fell(A, 1, false);
        trees.fell(TreeId { index: 2, ..A }, 2, false);
        let list = trees.to_list();
        assert_eq!(list.len(), 3 + 2 + 3 + 1, "two tiles, three trees");
        let back = from_list(&list).unwrap();
        assert_eq!(
            back,
            [(TreeId { index: 2, ..A }, 2), (A, 1), (B, 200)],
            "in order"
        );
        assert_eq!(from_list(&[]), Some(Vec::new()));
        assert_eq!(from_list(&[1, 2]), None);
        assert_eq!(from_list(&[1, 2, 3, 4]), None);
        assert_eq!(from_list(&[1 << 20, 2, 0]), None);
    }

    #[test]
    fn it_eases_down_and_rests() {
        assert_eq!(fall_share(0.0, 2.0), 0.0);
        assert!(fall_share(0.4, 2.0) < 0.1, "slow to start");
        assert_eq!(fall_share(1.6, 2.0), 1.0);
        assert!(fall_share(1.8, 2.0) < 1.0, "a small bounce");
        assert!((fall_share(f32::INFINITY, 2.0) - 1.0).abs() < 1e-6);
        assert!(fall_seconds(1.0) == 1.5 && fall_seconds(40.0) == MAX_FALL_SECONDS);
    }

    #[test]
    fn a_fallen_tree_lies_along_its_heading() {
        let mut layer = FoliageLayer::new("tree.glb");
        layer.collider = Some(FoliageCollider {
            radius: 0.2,
            height: 10.0,
        });
        layer.fell = Some(FoliageFell {
            momentum: 100.0,
            loss: None,
        });
        assert_eq!(layer.fell.unwrap().threshold(2.0), 400.0);
        assert_eq!(layer.fell.unwrap().taken(1.0), 10.0);
        let asset = crate::TerrainAsset::new((1, 1), Vec::new());
        let layout = TerrainLayout {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 10.0,
        };
        let query = TerrainQuery::new(layout, &asset);
        let standing = FoliageInstance {
            position: Vec3::ZERO,
            rotation: Quat::from_rotation_y(1.0),
            scale: 1.0,
        };
        let fall = Fall {
            heading: Fall::heading_of(Vec3::Z),
            age: f32::INFINITY,
            predicted: false,
        };
        let pose = fallen_pose(&query, &standing, &layer, &fall);
        let up = pose.rotation * Vec3::Y;
        assert!(up.z > 0.99 && up.y > 0.0 && up.y < 0.1, "{up}");
    }
}
