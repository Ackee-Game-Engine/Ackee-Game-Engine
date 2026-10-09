//! 2D drawing (Phase 58): tilemaps in chunks, culled to the view and drawn through the
//! sprite batches on both tiers, and 2D lights that light sprites and tiles per vertex with
//! shadows cast by occluder outlines.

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
    let points: Vec<Vec4> = corners
        .iter()
        .map(|c| clip * Vec4::new(c[0], c[1], 0.0, 1.0))
        .collect();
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
    for layer in &map.layers {
        for chunk in &layer.chunks {
            if chunk.quads.is_empty() {
                continue;
            }
            if !on_screen(chunk.bounds, clip) {
                culled += 1;
                continue;
            }
            for quad in &chunk.quads {
                let at = model
                    * Mat4::from_translation(Vec3::new(
                        quad.min[0] + quad.size[0] * 0.5,
                        quad.min[1] + quad.size[1] * 0.5,
                        0.0,
                    ));
                out.push((
                    at,
                    Sprite {
                        texture: layer.texture,
                        color: layer.color,
                        size: quad.size,
                        anchor: [0.5, 0.5],
                        layer: layer.layer,
                        flip_x: false,
                        flip_y: false,
                        uv_rect: quad.uv_rect,
                    },
                ));
            }
        }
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
}

impl Default for Light2d {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 1.0,
            radius: 5.0,
            shadows: true,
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

use ackee_2d::skeleton::{Affine, Skeleton};
use ackee_2d::tilemap::Tilemap;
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
    /// Set when the tiles change: the drawing, the chains and the occluders are rebuilt.
    pub dirty: bool,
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
        }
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
                                        uv_rect: self
                                            .set
                                            .uv_rect(self.set.shown(tile, seconds), self.sheet),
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
}

impl Component for Skeleton2d {}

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

pub fn pose_skeleton(world: &mut World, state: &Skeleton2d) {
    let clip = state.clip.as_deref().and_then(|c| state.skeleton.clip(c));
    let world_pose = state
        .skeleton
        .world_pose(&state.skeleton.local_pose(clip, state.seconds));
    for (slot, matrix) in state.skeleton.slot_transforms(&world_pose) {
        if let Some(&child) = state.slots.get(slot)
            && let Some(transform) = world.get_mut::<Transform>(child)
        {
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
