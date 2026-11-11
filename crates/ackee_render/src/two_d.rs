//! 2D drawing (Phase 58): tilemaps in chunks, culled to the view and drawn through the
//! sprite batches on both tiers; 2D skeletons' meshes ([`SpriteMesh`]) in the same batches;
//! and 2D lights that light sprites and tiles per pixel, through a mask of each light's
//! visibility polygon with a soft edge, and by their normal maps (Phase 58c).
//!
//! A scene without 2D lights draws its sprites as it always has: the same vertices, the same
//! pipeline. One with them ([`Ambient2d`]) draws them with the lit pipeline (see
//! `overlay.rs`).

pub use ackee_2d::light::Segment;
use ackee_core::handle::Handle;
use ackee_core::math::{Mat4, Vec3, Vec4};
use ackee_ecs::Component;

use crate::components::Sprite;
use crate::renderer::GpuTexture;

/// One tile, in its layer's space (x right, y up): its lower-left corner, size and region.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileQuad {
    pub min: [f32; 2],
    pub size: [f32; 2],
    pub uv_rect: [f32; 4],
}

/// A chunk's tiles and the rectangle they cover (min x, min y, max x, max y), for culling.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TileChunkRender {
    pub bounds: [f32; 4],
    pub quads: Vec<TileQuad>,
}

impl TileChunkRender {
    pub fn new(quads: Vec<TileQuad>) -> Self {
        let bounds = quads.iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[a, b, c, d], q| {
                [
                    a.min(q.min[0]),
                    b.min(q.min[1]),
                    c.max(q.min[0] + q.size[0]),
                    d.max(q.min[1] + q.size[1]),
                ]
            },
        );
        Self { bounds, quads }
    }
}

/// One tile layer as drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TileLayerRender {
    pub texture: Option<Handle<GpuTexture>>,
    /// The tile set's normal sheet, for 2D lights (Phase 58c).
    pub normal_map: Option<Handle<GpuTexture>>,
    /// Sprite layer: higher draws on top.
    pub layer: i32,
    pub color: [f32; 4],
    pub chunks: Vec<TileChunkRender>,
}

/// A tilemap as the renderer draws it, kept up to date by the engine as tiles change and
/// animate.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TilemapRender {
    pub layers: Vec<TileLayerRender>,
}

impl Component for TilemapRender {}

/// Whether a rectangle of the plane under `model` is on screen under `view_proj`.
fn on_screen(bounds: [f32; 4], clip: Mat4) -> bool {
    let corners = [
        [bounds[0], bounds[1]],
        [bounds[2], bounds[1]],
        [bounds[2], bounds[3]],
        [bounds[0], bounds[3]],
    ];
    let points = corners.map(|c| clip * Vec4::new(c[0], c[1], 0.0, 1.0));
    // Outside when every corner is beyond the same clip plane.
    let outside = |f: &dyn Fn(&Vec4) -> bool| points.iter().all(f);
    !(outside(&|p| p.x < -p.w)
        || outside(&|p| p.x > p.w)
        || outside(&|p| p.y < -p.w)
        || outside(&|p| p.y > p.w))
}

/// The sprites of the chunks of `map` (placed by `model`) that `view_proj` sees.
pub fn visible_tiles(
    map: &TilemapRender,
    model: Mat4,
    view_proj: Mat4,
    out: &mut Vec<(Mat4, Sprite)>,
) -> u32 {
    let clip = view_proj * model;
    let mut culled = 0;
    // The chunks on screen first, so the list grows once for all of their tiles.
    let mut visible: Vec<(&TileLayerRender, &TileChunkRender)> = Vec::new();
    let mut tiles = 0;
    for layer in &map.layers {
        for chunk in &layer.chunks {
            if chunk.quads.is_empty() {
                continue;
            }
            if !on_screen(chunk.bounds, clip) {
                culled += 1;
                continue;
            }
            tiles += chunk.quads.len();
            visible.push((layer, chunk));
        }
    }
    out.reserve(tiles);
    // `model * Mat4::from_translation(centre)` as glam multiplies it, a column at a time: the
    // first three columns are the same for every tile, and only the last is worked out per
    // tile, to the same bits.
    let (x_axis, y_axis, z_axis) = (model * Vec4::X, model * Vec4::Y, model * Vec4::Z);
    for (layer, chunk) in visible {
        let template = Sprite {
            texture: layer.texture,
            color: layer.color,
            size: [0.0; 2],
            anchor: [0.5, 0.5],
            layer: layer.layer,
            flip_x: false,
            flip_y: false,
            uv_rect: [0.0; 4],
            normal_map: layer.normal_map,
        };
        out.extend(chunk.quads.iter().map(|quad| {
            let centre = Vec3::new(
                quad.min[0] + quad.size[0] * 0.5,
                quad.min[1] + quad.size[1] * 0.5,
                0.0,
            );
            let at = Mat4::from_cols(x_axis, y_axis, z_axis, model * centre.extend(1.0));
            (
                at,
                Sprite {
                    size: quad.size,
                    uv_rect: quad.uv_rect,
                    ..template
                },
            )
        }));
    }
    culled
}

/// A 2D light: lights sprites and tiles within `radius` of it, in the plane, with shadows
/// cast by [`Occluder2d`] outlines when `shadows` is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light2d {
    /// Linear RGB.
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
    pub shadows: bool,
    /// World units above the plane, which normal-mapped sprites are shaded from.
    pub height: f32,
    /// World units the shadows' edges soften over at the light's radius (none at the light).
    pub softness: f32,
    /// World units the light reaches into the occluders it falls on, so the faces of walls
    /// toward it are lit.
    pub penetration: f32,
}

impl Default for Light2d {
    fn default() -> Self {
        let desc = ackee_2d::light::Light2dDesc::default();
        Self {
            color: desc.color,
            intensity: desc.intensity,
            radius: desc.radius,
            shadows: desc.shadows,
            height: desc.height,
            softness: desc.softness,
            penetration: desc.penetration,
        }
    }
}

impl Component for Light2d {}

/// Edges that block 2D light, in the entity's space (a tilemap's outline, a sprite's).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Occluder2d {
    pub segments: Vec<Segment>,
}

impl Component for Occluder2d {}

/// The scene's 2D lighting: the light everything has, shadowed or not. A scene with this
/// resource draws its sprites lit; one without draws them as they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ambient2d(pub [f32; 3]);

/// The 2D lights of a frame, in world space.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lighting2d {
    pub ambient: [f32; 3],
    pub lights: Vec<([f32; 2], Light2d)>,
    pub occluders: Vec<Segment>,
}

impl Lighting2d {
    /// The light reaching a point of the plane: the ambient plus each light's colour with a
    /// smooth falloff to its radius, where nothing blocks it.
    pub fn at(&self, point: [f32; 2]) -> [f32; 3] {
        let mut light = self.ambient;
        for (origin, l) in &self.lights {
            let (dx, dy) = (point[0] - origin[0], point[1] - origin[1]);
            let d = (dx * dx + dy * dy).sqrt();
            if d >= l.radius {
                continue;
            }
            // A point a hair inside the occluder's own edge is lit from its side.
            if l.shadows && !ackee_2d::light::lit(*origin, l.radius, &self.occluders, point) {
                continue;
            }
            let falloff = (1.0 - d / l.radius).powi(2) * l.intensity;
            for (channel, color) in light.iter_mut().zip(l.color) {
                *channel += color * falloff;
            }
        }
        light
    }
}

// ----- Tilemaps and skeletons in play (Phase 58) ------------------------------------------

use std::collections::BTreeSet;

use ackee_2d::skeleton::{Affine, Skeleton};
use ackee_2d::tilemap::{CHUNK, Chunk, EMPTY, Tilemap, chunk_of};
use ackee_2d::tileset::{TileCollision, TileSet};
use ackee_core::math::Quat;
use ackee_ecs::{Entity, World};
use ackee_scene::Transform;

/// A tilemap in play: its map, its tile set, and what was last drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Tilemap2d {
    pub map: Tilemap,
    pub set: TileSet,
    /// The sheet's size in texels.
    pub sheet: [u32; 2],
    pub texture: Option<Handle<GpuTexture>>,
    /// The animated tiles' frames when last drawn.
    pub shown: Vec<u16>,
    /// Set when the tiles change: every chunk's cells are compared with what it was drawn
    /// from and the changed ones drawn again, and the chains and the occluders are rebuilt.
    /// [`Tilemap2d::touch`] names the cells that changed instead, so nothing is compared.
    pub dirty: bool,
    /// Chunks marked by [`Tilemap2d::touch`] since the drawing was last brought up to date:
    /// the layer's index and the chunk.
    touched: BTreeSet<(usize, (i32, i32))>,
    /// The sheet's region of `texture`: the whole of it, or its region of an atlas page the
    /// cook packed it onto (Phase 58d).
    pub region: [f32; 4],
    /// The tile set's normal sheet (Phase 58c).
    pub normal_map: Option<Handle<GpuTexture>>,
}

impl Component for Tilemap2d {}

impl Tilemap2d {
    pub fn new(
        map: Tilemap,
        set: TileSet,
        sheet: [u32; 2],
        texture: Option<Handle<GpuTexture>>,
    ) -> Self {
        Self {
            map,
            set,
            sheet,
            texture,
            shown: Vec::new(),
            dirty: true,
            touched: BTreeSet::new(),
            region: [0.0, 0.0, 1.0, 1.0],
            normal_map: None,
        }
    }

    /// A tile's region of the texture as shown at `seconds`: its region of the sheet, in the
    /// sheet's region of the texture.
    pub fn tile_uv(&self, tile: u16, seconds: f64) -> [f32; 4] {
        ackee_2d::atlas::map_uv(
            self.region,
            self.set.uv_rect(self.set.shown(tile, seconds), self.sheet),
        )
    }

    /// Marks the cells from `from` to `to` (corners, inclusive) of layer `layer` (an index
    /// into the map's layers) as changed: the next [`Tilemap2d::redraw`] draws their chunks
    /// again, and the chains and the occluders are rebuilt, without comparing the other
    /// chunks as `dirty` does.
    pub fn touch(&mut self, layer: usize, from: (i32, i32), to: (i32, i32)) {
        let (low, _) = chunk_of(from.0.min(to.0), from.1.min(to.1));
        let (high, _) = chunk_of(from.0.max(to.0), from.1.max(to.1));
        for cy in low.1..=high.1 {
            for cx in low.0..=high.0 {
                self.touched.insert((layer, (cx, cy)));
            }
        }
    }

    /// Whether cells changed since the drawing was last brought up to date: `dirty` is set
    /// or a cell was [touched](Tilemap2d::touch).
    pub fn changed(&self) -> bool {
        self.dirty || !self.touched.is_empty()
    }

    /// Every animated tile's frame at `seconds`, in tile order.
    pub fn frames_at(&self, seconds: f64) -> Vec<u16> {
        self.set
            .tiles
            .iter()
            .filter(|(_, info)| info.animation.is_some())
            .map(|(&tile, _)| self.set.shown(tile, seconds))
            .collect()
    }

    /// The map as drawn at `seconds`.
    pub fn render(&self, seconds: f64) -> TilemapRender {
        let [cw, ch] = self.map.cell_size;
        TilemapRender {
            layers: self
                .map
                .layers
                .iter()
                .map(|layer| TileLayerRender {
                    texture: self.texture,
                    normal_map: self.normal_map,
                    layer: layer.layer,
                    color: [1.0; 4],
                    chunks: layer
                        .chunks
                        .iter()
                        .map(|(&(cx, cy), chunk)| {
                            let size = ackee_2d::tilemap::CHUNK;
                            let quads = chunk
                                .tiles
                                .iter()
                                .enumerate()
                                .filter(|(_, t)| **t != ackee_2d::tilemap::EMPTY)
                                .map(|(i, &tile)| {
                                    let (x, y) =
                                        (cx * size + i as i32 % size, cy * size + i as i32 / size);
                                    TileQuad {
                                        min: [x as f32 * cw, -(y + 1) as f32 * ch],
                                        size: [cw, ch],
                                        uv_rect: self.tile_uv(tile, seconds),
                                    }
                                })
                                .collect();
                            TileChunkRender::new(quads)
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// Brings `render` up to date with the map at `seconds`, as [`Tilemap2d::render`] would
    /// draw it, building again only what changed: when `dirty` is set, the chunks whose cells
    /// differ from what `cache` says they were drawn from; otherwise the chunks
    /// [touched](Tilemap2d::touch); and when an animated tile turned, only the regions of the
    /// quads that show it. Everything is built again when the tile set, the sheet, the cell
    /// size or the layers changed, or `render` was not drawn with `cache`.
    pub fn redraw(
        &mut self,
        render: &mut TilemapRender,
        cache: &mut TilemapDrawCache,
        seconds: f64,
    ) -> Redraw {
        let frames = self.frames_at(seconds);
        let mut done = Redraw {
            tiles_changed: self.changed(),
            ..Redraw::default()
        };
        let layers = self.map.layers.len();
        let fresh = cache.set.as_ref() != Some(&self.set)
            || cache.sheet != self.sheet
            || cache.region != self.region
            || cache.cell_size != self.map.cell_size
            || cache.layers.len() != layers
            || render.layers.len() != layers
            || render
                .layers
                .iter()
                .zip(&cache.layers)
                .any(|(drawn, cached)| drawn.chunks.len() != cached.len());
        let turned = frames != self.shown;
        if !fresh && !turned && !done.tiles_changed {
            return done;
        }
        if fresh {
            let count = self.set.count as u16;
            cache.set = Some(self.set.clone());
            cache.sheet = self.sheet;
            cache.region = self.region;
            cache.cell_size = self.map.cell_size;
            cache.animates = (0..count)
                .map(|t| self.set.info(t).is_some_and(|i| i.animation.is_some()))
                .collect();
            cache.regions = (0..count).map(|t| self.tile_uv(t, seconds)).collect();
            cache.layers = vec![Vec::new(); layers];
            render.layers = vec![TileLayerRender::default(); layers];
        } else if turned {
            // The animated tiles' regions at `seconds`, and the quads that show them.
            for (&tile, info) in &self.set.tiles {
                if info.animation.is_some()
                    && let Some(region) = cache.regions.get_mut(usize::from(tile))
                {
                    *region = self.tile_uv(tile, seconds);
                }
            }
            for (drawn, cached) in render.layers.iter_mut().zip(&cache.layers) {
                for (chunk, cached) in drawn.chunks.iter_mut().zip(cached) {
                    for &(quad, tile) in &cached.animated {
                        chunk.quads[quad as usize].uv_rect =
                            self.region(&cache.regions, tile, seconds);
                        done.quads_turned += 1;
                    }
                }
            }
        }
        let TilemapDrawCache {
            layers: cached_layers,
            regions,
            animates,
            ..
        } = cache;
        let looks = Looks {
            map: self,
            regions,
            animates,
            seconds,
        };
        for (index, ((layer, drawn), cached)) in self
            .map
            .layers
            .iter()
            .zip(&mut render.layers)
            .zip(cached_layers)
            .enumerate()
        {
            drawn.texture = self.texture;
            drawn.normal_map = self.normal_map;
            drawn.layer = layer.layer;
            drawn.color = [1.0; 4];
            if fresh || self.dirty {
                looks.compare_all(layer, drawn, cached, &mut done);
            } else {
                let range = (index, (i32::MIN, i32::MIN))..=(index, (i32::MAX, i32::MAX));
                for &(_, at) in self.touched.range(range) {
                    looks.compare_one(layer, at, drawn, cached, &mut done);
                }
            }
        }
        self.dirty = false;
        self.touched.clear();
        self.shown = frames;
        done
    }

    /// A tile's region of the sheet as shown at `seconds`, from `regions` where it has it.
    fn region(&self, regions: &[[f32; 4]], tile: u16, seconds: f64) -> [f32; 4] {
        match regions.get(usize::from(tile)) {
            Some(&region) => region,
            None => self.tile_uv(tile, seconds),
        }
    }

    /// The outline of the collision layers' tiles, in the map's space (world units, y up):
    /// whole tiles merged into closed chains, and each polygon tile's own outline.
    pub fn outlines(&self) -> Vec<Vec<[f32; 2]>> {
        let [cw, ch] = self.map.cell_size;
        let mut out = Vec::new();
        for layer in self.map.layers.iter().filter(|l| l.collision) {
            let solid =
                |x: i32, y: i32| *self.set.collision(layer.get(x, y)) == TileCollision::Full;
            for chain in ackee_2d::chains::chains(layer.cells().map(|(x, y, _)| (x, y)), solid) {
                out.push(
                    chain
                        .into_iter()
                        .map(|[x, y]| [x as f32 * cw, y as f32 * ch])
                        .collect(),
                );
            }
            for (x, y, tile) in layer.cells() {
                if let TileCollision::Polygon(points) = self.set.collision(tile) {
                    out.push(
                        points
                            .iter()
                            .map(|p| [(x as f32 + p[0]) * cw, -(y as f32 + p[1]) * ch])
                            .collect(),
                    );
                }
            }
        }
        out
    }
}

/// What a tilemap's drawing was last built from, chunk by chunk, so that a change draws again
/// only the chunks it touched and an animated tile's turn rewrites only the regions of the
/// quads that show it. Kept beside the [`TilemapRender`] by [`Tilemap2d::redraw`].
#[derive(Debug, Clone, Default)]
pub struct TilemapDrawCache {
    /// Each layer's chunks, in the order of its [`TileLayerRender::chunks`].
    layers: Vec<Vec<ChunkCache>>,
    /// Each tile of the set's region of the sheet as last shown, by tile.
    regions: Vec<[f32; 4]>,
    /// Whether each tile of the set is animated, by tile.
    animates: Vec<bool>,
    /// What every quad depends on besides its cell.
    set: Option<TileSet>,
    sheet: [u32; 2],
    region: [f32; 4],
    cell_size: [f32; 2],
}

impl Component for TilemapDrawCache {}

impl TilemapDrawCache {
    /// Chunks drawn, over every layer.
    pub fn chunks(&self) -> usize {
        self.layers.iter().map(Vec::len).sum()
    }
}

/// A chunk as last drawn: where it is, the cells it was drawn from and its animated tiles.
#[derive(Debug, Clone)]
struct ChunkCache {
    at: (i32, i32),
    tiles: Vec<u16>,
    /// Each animated tile's quad, and the tile.
    animated: Vec<(u32, u16)>,
}

/// What one [`Tilemap2d::redraw`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Redraw {
    /// Whether cells may have changed (`dirty` was set or cells were touched), so the
    /// collision outline is built again.
    pub tiles_changed: bool,
    /// Chunks whose quads were built (again, or for the first time).
    pub chunks_built: usize,
    /// Chunks no longer drawn, their cells all erased.
    pub chunks_dropped: usize,
    /// Quads of animated tiles given their new frame's region.
    pub quads_turned: usize,
}

/// What a chunk's quads are built from.
struct Looks<'a> {
    map: &'a Tilemap2d,
    regions: &'a [[f32; 4]],
    animates: &'a [bool],
    seconds: f64,
}

impl Looks<'_> {
    /// A chunk's quads, as [`Tilemap2d::render`] builds them, and what they were built from.
    fn build(&self, at: (i32, i32), chunk: &Chunk) -> (TileChunkRender, ChunkCache) {
        let [cw, ch] = self.map.map.cell_size;
        let (cx, cy) = at;
        let mut quads = Vec::with_capacity(chunk.tiles.iter().filter(|&&t| t != EMPTY).count());
        let mut animated = Vec::new();
        for (i, &tile) in chunk.tiles.iter().enumerate() {
            if tile == EMPTY {
                continue;
            }
            let (x, y) = (cx * CHUNK + i as i32 % CHUNK, cy * CHUNK + i as i32 / CHUNK);
            if self
                .animates
                .get(usize::from(tile))
                .copied()
                .unwrap_or_else(|| {
                    self.map
                        .set
                        .info(tile)
                        .is_some_and(|info| info.animation.is_some())
                })
            {
                animated.push((quads.len() as u32, tile));
            }
            quads.push(TileQuad {
                min: [x as f32 * cw, -(y + 1) as f32 * ch],
                size: [cw, ch],
                uv_rect: self.map.region(self.regions, tile, self.seconds),
            });
        }
        (
            TileChunkRender::new(quads),
            ChunkCache {
                at,
                tiles: chunk.tiles.clone(),
                animated,
            },
        )
    }

    /// Every chunk of `layer` compared with what it was drawn from: changed and new ones
    /// built, unchanged ones kept, erased ones dropped.
    fn compare_all(
        &self,
        layer: &ackee_2d::tilemap::TileLayer,
        drawn: &mut TileLayerRender,
        cached: &mut Vec<ChunkCache>,
        done: &mut Redraw,
    ) {
        let mut old = std::mem::take(cached)
            .into_iter()
            .zip(std::mem::take(&mut drawn.chunks))
            .peekable();
        drawn.chunks.reserve(layer.chunks.len());
        cached.reserve(layer.chunks.len());
        for (&at, chunk) in &layer.chunks {
            while old.next_if(|(c, _)| c.at < at).is_some() {
                done.chunks_dropped += 1;
            }
            match old.next_if(|(c, _)| c.at == at) {
                Some((c, d)) if c.tiles == chunk.tiles => {
                    cached.push(c);
                    drawn.chunks.push(d);
                }
                _ => {
                    let (d, c) = self.build(at, chunk);
                    cached.push(c);
                    drawn.chunks.push(d);
                    done.chunks_built += 1;
                }
            }
        }
        done.chunks_dropped += old.count();
    }

    /// One chunk of `layer` compared with what it was drawn from.
    fn compare_one(
        &self,
        layer: &ackee_2d::tilemap::TileLayer,
        at: (i32, i32),
        drawn: &mut TileLayerRender,
        cached: &mut Vec<ChunkCache>,
        done: &mut Redraw,
    ) {
        match (
            layer.chunks.get(&at),
            cached.binary_search_by_key(&at, |c| c.at),
        ) {
            (Some(chunk), Ok(i)) => {
                if cached[i].tiles != chunk.tiles {
                    let (d, c) = self.build(at, chunk);
                    (drawn.chunks[i], cached[i]) = (d, c);
                    done.chunks_built += 1;
                }
            }
            (Some(chunk), Err(i)) => {
                let (d, c) = self.build(at, chunk);
                drawn.chunks.insert(i, d);
                cached.insert(i, c);
                done.chunks_built += 1;
            }
            (None, Ok(i)) => {
                drawn.chunks.remove(i);
                cached.remove(i);
                done.chunks_dropped += 1;
            }
            (None, Err(_)) => {}
        }
    }
}

/// A 2D skeleton in play: its bones and clips, the clip playing, and a sprite entity a slot.
#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton2d {
    pub skeleton: Skeleton,
    pub clip: Option<String>,
    pub seconds: f32,
    pub speed: f32,
    /// The sprite of each slot, as children of the skeleton's entity.
    pub slots: Vec<Entity>,
    /// World units a source pixel.
    pub scale: f32,
    /// The clip's events its last step passed (Phase 58d), in order: what gameplay hears of
    /// footsteps and sounds.
    pub fired: Vec<ackee_2d::skeleton::ClipEvent>,
}

impl Component for Skeleton2d {}

/// Triangles of a texture, drawn with the sprites (in their sorted, texture-batched list): a
/// 2D skeleton's mesh slot (Phase 58d), its vertices in its entity's space.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpriteMesh {
    /// `None` draws the triangles in `color`.
    pub texture: Option<Handle<GpuTexture>>,
    pub normal_map: Option<Handle<GpuTexture>>,
    /// Linear RGBA tint.
    pub color: [f32; 4],
    /// Sprite layer: higher draws on top.
    pub layer: i32,
    /// Each vertex in the plane of the entity.
    pub positions: Vec<[f32; 2]>,
    /// Each vertex's texture coordinates (v down).
    pub uvs: Vec<[f32; 2]>,
    /// Three vertex indices a triangle.
    pub indices: Vec<u32>,
}

impl Component for SpriteMesh {}

impl Skeleton2d {
    /// Plays `clip` from its start; false when the skeleton has no such clip.
    pub fn play(&mut self, clip: &str) -> bool {
        if self.skeleton.clip(clip).is_none() {
            return false;
        }
        self.clip = Some(clip.to_owned());
        self.seconds = 0.0;
        true
    }
}

/// An affine pose as a transform: translation, the rotation of its x axis, and the lengths of
/// its axes (a skew is not kept).
pub fn affine_transform(m: Affine, scale: f32) -> Transform {
    let angle = m[1].atan2(m[0]);
    let sx = (m[0] * m[0] + m[1] * m[1]).sqrt();
    let det = m[0] * m[3] - m[1] * m[2];
    let sy = (m[2] * m[2] + m[3] * m[3]).sqrt() * det.signum();
    Transform {
        translation: Vec3::new(m[4] * scale, m[5] * scale, 0.0),
        rotation: Quat::from_rotation_z(angle),
        scale: Vec3::new(sx, sy, 1.0),
    }
}

/// Poses a skeleton's slots at its clip's time, its IK applied: an image slot's sprite by
/// its transform, a mesh slot's triangles by their vertices, bent by the clip's deform frames.
pub fn pose_skeleton(world: &mut World, state: &Skeleton2d) {
    let clip = state.clip.as_deref().and_then(|c| state.skeleton.clip(c));
    let world_pose = state.skeleton.pose(clip, state.seconds);
    for (slot, matrix) in state.skeleton.slot_transforms(&world_pose) {
        let Some(&child) = state.slots.get(slot) else {
            continue;
        };
        if state.skeleton.slots[slot].mesh.is_some() {
            let deform = state.skeleton.deform(clip, state.seconds, slot);
            if let Some(vertices) =
                state
                    .skeleton
                    .mesh_vertices(slot, &world_pose, deform.as_deref())
                && let Some(mesh) = world.get_mut::<SpriteMesh>(child)
            {
                mesh.positions = vertices
                    .into_iter()
                    .map(|[x, y]| [x * state.scale, y * state.scale])
                    .collect();
            }
        } else if let Some(transform) = world.get_mut::<Transform>(child) {
            *transform = affine_transform(matrix, state.scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_off_screen_are_culled() {
        let quad = |x: f32| TileQuad {
            min: [x, 0.0],
            size: [1.0, 1.0],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
        };
        let map = TilemapRender {
            layers: vec![TileLayerRender {
                chunks: vec![
                    TileChunkRender::new(vec![quad(0.0), quad(1.0)]),
                    TileChunkRender::new(vec![quad(100.0)]),
                ],
                color: [1.0; 4],
                ..Default::default()
            }],
        };
        // An orthographic view of -10..10 on both axes.
        #[allow(deprecated)]
        let view_proj = Mat4::orthographic_rh(-10.0, 10.0, -10.0, 10.0, -1.0, 1.0);
        let mut out = Vec::new();
        let culled = visible_tiles(&map, Mat4::IDENTITY, view_proj, &mut out);
        assert_eq!((out.len(), culled), (2, 1));
        assert_eq!(out[1].0.w_axis.x, 1.5, "a tile's centre");
    }

    /// The tile sets of the redraw tests: tile 9 turns through 9, 10 and 11 at 4 frames a
    /// second, tile 20 is still.
    fn turning_map(cells: i32) -> Tilemap2d {
        let set = TileSet::parse(
            r#"(
                sheet: "tiles.png",
                tile_size: (16, 16),
                columns: 8,
                count: 64,
                spacing: 1,
                margin: 2,
                tiles: { 9: (animation: Some((frames: [9, 10, 11], fps: 4.0))) },
            )"#,
        )
        .unwrap();
        let mut map = Tilemap::new("tiles.tileset.ron");
        map.cell_size = [0.5, 0.75];
        let mut layer = ackee_2d::tilemap::TileLayer::new("ground");
        let mut seed = 7u32;
        for y in -cells / 2..cells / 2 {
            for x in -cells / 2..cells / 2 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let tile = match seed >> 28 {
                    0 => 9,
                    1 => continue,
                    t => t as u16 + 20,
                };
                layer.set(x, y, tile);
            }
        }
        map.layers.push(layer);
        let mut top = ackee_2d::tilemap::TileLayer::new("top");
        top.layer = 2;
        top.rect((3, 3), (5, 40), 21);
        map.layers.push(top);
        Tilemap2d::new(map, set, [140, 80], Some(Handle::from_raw_parts(3, 0)))
    }

    #[test]
    fn painting_a_tile_draws_only_its_chunk_again() {
        let mut state = turning_map(96);
        let (mut render, mut cache) = (TilemapRender::default(), TilemapDrawCache::default());
        let first = state.redraw(&mut render, &mut cache, 0.0);
        let chunks = cache.chunks();
        assert_eq!((first.chunks_built, first.chunks_dropped), (chunks, 0));
        assert!(chunks > 9, "{chunks} chunks");
        assert_eq!(render, state.render(0.0));
        // Nothing changed: nothing is done.
        let idle = state.redraw(&mut render, &mut cache, 0.1);
        assert_eq!(idle, Redraw::default());

        // A tile painted and the map marked dirty: every chunk is compared, one is built.
        state.map.layers[0].set(5, -7, 40);
        state.dirty = true;
        let painted = state.redraw(&mut render, &mut cache, 0.1);
        assert!(painted.tiles_changed);
        assert_eq!((painted.chunks_built, painted.chunks_dropped), (1, 0));
        assert_eq!(render, state.render(0.1));

        // The same with the cell touched instead: only its chunk is looked at.
        state.map.layers[1].set(4, 20, 22);
        state.touch(1, (4, 20), (4, 20));
        assert!(state.changed() && !state.dirty);
        let touched = state.redraw(&mut render, &mut cache, 0.1);
        assert_eq!((touched.chunks_built, touched.chunks_dropped), (1, 0));
        assert_eq!(render, state.render(0.1));
        assert!(!state.changed());

        // A touch across a chunk's corner looks at the four chunks, and builds the two whose
        // cells changed.
        state.map.layers[0].set(-1, -1, 41);
        state.map.layers[0].set(0, 0, 42);
        state.touch(0, (-1, -1), (0, 0));
        let corner = state.redraw(&mut render, &mut cache, 0.1);
        assert_eq!(corner.chunks_built, 2);
        assert_eq!(render, state.render(0.1));
    }

    #[test]
    fn an_edited_map_draws_as_it_would_from_scratch() {
        let mut state = turning_map(80);
        let (mut render, mut cache) = (TilemapRender::default(), TilemapDrawCache::default());
        state.redraw(&mut render, &mut cache, 0.0);
        let at = |state: &Tilemap2d| state.map.layers[0].chunks.len();
        let before = at(&state);
        // A chunk erased whole, one made far off at negative cells, a rectangle across four,
        // a flood fill, and a whole layer's tiles changed: some marked dirty, some touched.
        state.map.layers[0].rect((0, 0), (31, 31), ackee_2d::tilemap::EMPTY);
        state.map.layers[0].set(-300, -200, 40);
        state.dirty = true;
        let dirty = state.redraw(&mut render, &mut cache, 0.3);
        assert_eq!((dirty.chunks_built, dirty.chunks_dropped), (1, 1));
        assert_eq!(at(&state), before);
        assert_eq!(render, state.render(0.3));

        state.map.layers[0].rect((20, 20), (40, 40), 9);
        state.touch(0, (20, 20), (40, 40));
        state.map.layers[0].set(-300, -200, ackee_2d::tilemap::EMPTY);
        state.touch(0, (-300, -200), (-300, -200));
        let touched = state.redraw(&mut render, &mut cache, 0.6);
        assert_eq!((touched.chunks_built, touched.chunks_dropped), (4, 1));
        assert_eq!(render, state.render(0.6));

        state.map.layers[0].fill(-40, -40, 24, [-40, -40, 39, 39]);
        state.map.layers[1].layer = -1;
        state.dirty = true;
        state.redraw(&mut render, &mut cache, 0.6);
        assert_eq!(render, state.render(0.6));

        // A new layer, a new cell size, a new sheet: all of it drawn again.
        state
            .map
            .layers
            .push(ackee_2d::tilemap::TileLayer::new("more"));
        state.map.layers[2].set(1, 1, 9);
        state.dirty = true;
        let layered = state.redraw(&mut render, &mut cache, 0.6);
        assert_eq!(layered.chunks_built, cache.chunks());
        assert_eq!(render, state.render(0.6));
        state.map.cell_size = [1.0, 1.0];
        state.sheet = [256, 256];
        state.dirty = true;
        state.redraw(&mut render, &mut cache, 0.9);
        assert_eq!(render, state.render(0.9));
        // A drawing that is not the cache's is drawn again whole.
        let mut other = TilemapRender::default();
        state.dirty = true;
        state.redraw(&mut other, &mut cache, 0.9);
        assert_eq!(other, state.render(0.9));
    }

    #[test]
    fn animated_tiles_turn_without_building_a_chunk() {
        let mut state = turning_map(64);
        let (mut render, mut cache) = (TilemapRender::default(), TilemapDrawCache::default());
        state.redraw(&mut render, &mut cache, 0.0);
        let turning: usize = state.map.layers[0]
            .cells()
            .filter(|&(_, _, t)| t == 9)
            .count();
        assert!(turning > 50, "{turning} animated tiles");
        let (set, sheet) = (state.set.clone(), state.sheet);
        let shows = |render: &TilemapRender, frame: u16| {
            let uv = set.uv_rect(frame, sheet);
            render.layers[0]
                .chunks
                .iter()
                .flat_map(|c| &c.quads)
                .filter(|q| q.uv_rect == uv)
                .count()
        };
        assert_eq!(shows(&render, 9), turning);
        // Through the frames at 4 a second: on a turn, the quads' regions are rewritten in
        // place and no chunk is built.
        let mut seconds = 0.0;
        for (frame, at) in [(9, 0.1), (10, 0.3), (11, 0.6), (9, 0.8), (10, 1.0)] {
            let done = state.redraw(&mut render, &mut cache, at);
            let turned = frame != state.set.shown(9, seconds);
            seconds = at;
            assert_eq!(done.chunks_built, 0, "at {at}");
            assert!(!done.tiles_changed);
            assert_eq!(
                done.quads_turned,
                if turned { turning } else { 0 },
                "at {at}"
            );
            assert_eq!(shows(&render, frame), turning, "frame {frame} at {at}");
            assert_eq!(render, state.render(at), "at {at}");
        }
        // A frame turn and a paint at once.
        state.map.layers[0].set(2, 2, 9);
        state.touch(0, (2, 2), (2, 2));
        let both = state.redraw(&mut render, &mut cache, 1.3);
        assert_eq!(both.chunks_built, 1);
        assert_eq!(render, state.render(1.3));
    }

    #[test]
    fn visible_tiles_place_tiles_as_the_matrix_product_does() {
        let state = turning_map(64);
        let map = state.render(0.0);
        let model = Mat4::from_scale_rotation_translation(
            Vec3::new(1.3, 0.7, 1.0),
            Quat::from_rotation_z(0.37),
            Vec3::new(-3.1, 2.9, 0.25),
        );
        #[allow(deprecated)]
        let view_proj = Mat4::orthographic_rh(-40.0, 40.0, -40.0, 40.0, -10.0, 10.0);
        let mut out = Vec::new();
        visible_tiles(&map, model, view_proj, &mut out);
        assert!(out.len() > 1000);
        let mut expected = Vec::new();
        let clip = view_proj * model;
        for layer in &map.layers {
            for chunk in layer.chunks.iter().filter(|c| on_screen(c.bounds, clip)) {
                for quad in &chunk.quads {
                    let at = model
                        * Mat4::from_translation(Vec3::new(
                            quad.min[0] + quad.size[0] * 0.5,
                            quad.min[1] + quad.size[1] * 0.5,
                            0.0,
                        ));
                    expected.push((at, quad.uv_rect, layer.layer));
                }
            }
        }
        let got: Vec<_> = out.iter().map(|(m, s)| (*m, s.uv_rect, s.layer)).collect();
        // The same bits, not merely close.
        let bits = |v: &[(Mat4, [f32; 4], i32)]| -> Vec<u32> {
            v.iter()
                .flat_map(|(m, uv, _)| m.to_cols_array().into_iter().chain(*uv))
                .map(f32::to_bits)
                .collect()
        };
        assert_eq!(bits(&got), bits(&expected));
        assert_eq!(got.len(), expected.len());
    }

    #[test]
    fn a_wall_shadows_what_is_behind_it() {
        let lighting = Lighting2d {
            ambient: [0.1; 3],
            lights: vec![([0.0, 0.0], Light2d::default())],
            occluders: vec![([2.0, -1.0], [2.0, 1.0])],
        };
        assert!(lighting.at([1.0, 0.0])[0] > 0.5);
        assert_eq!(lighting.at([3.0, 0.0]), [0.1; 3], "in shadow: ambient only");
        assert_eq!(lighting.at([6.0, 0.0]), [0.1; 3], "out of range");
    }
}

/// Draws the entity's [`Sprite`] as a nine-slice: its frame's borders (in texels of a frame
/// `texels` in size) keep `units_per_texel` world units each as the sprite stretches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NineSliceSprite {
    pub slice: ackee_2d::nine_slice::NineSlice,
    pub texels: [f32; 2],
    pub units_per_texel: f32,
}

impl Component for NineSliceSprite {}

/// The nine sprites a nine-slice sprite draws as.
pub fn nine_slices(
    matrix: Mat4,
    sprite: &Sprite,
    nine: &NineSliceSprite,
    out: &mut Vec<(Mat4, Sprite)>,
) {
    let [w, h] = sprite.size;
    // The quads are laid out from the sprite's bottom-left corner.
    let origin = Vec3::new(-sprite.anchor[0] * w, -sprite.anchor[1] * h, 0.0);
    for quad in nine.slice.quads(
        sprite.size,
        sprite.uv_rect,
        nine.texels,
        nine.units_per_texel,
    ) {
        let [x, y, qw, qh] = quad.rect;
        let at =
            matrix * Mat4::from_translation(origin + Vec3::new(x + qw * 0.5, y + qh * 0.5, 0.0));
        out.push((
            at,
            Sprite {
                size: [qw, qh],
                anchor: [0.5, 0.5],
                uv_rect: quad.uv_rect,
                flip_x: false,
                flip_y: false,
                ..*sprite
            },
        ));
    }
}
