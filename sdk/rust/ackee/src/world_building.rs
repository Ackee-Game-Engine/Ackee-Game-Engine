//! Building on a large world while the game runs (ABI 1.62, ADR 0162).
//!
//! - [`Context::road_build`] makes a road, a railway or a path of any shape cut across
//!   ([`RoadProfile`]), with decks and supports where it crosses a valley and walls where it cuts
//!   a slope. [`Context::road_junction_build`] joins their ends.
//! - [`Context::terrain_buildable`] says whether something can stand on a piece of ground and
//!   [`Context::terrain_level_area`] makes it level.
//! - [`Context::terrain_import_heightmap`] lays a heightmap image on the ground.
//! - [`Context::overlay_set`] and [`Context::overlay_show`] tint the world by a grid of the game's
//!   own values, and [`Context::overlay_legend`] draws what the colours mean.
//! - [`Context::world_set_bounds`] says which part of the world gameplay may change.
//!
//! Roads and junctions are entities, with the [`Road`](crate::Road) and
//! [`RoadJunction`](crate::RoadJunction) query terms; despawn one to remove it. A project that
//! sets `[game] save_world_edits` has all but the overlays in its saves. On an older host every
//! call answers `false` or `None` and does nothing.

use ackee_script_api::*;

use crate::{
    Align, Color, Context, Entity, LayerMask, MaterialRef, Rect, TerrainClear, Vec2, Vec3,
};

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn some(entity: AckeeEntity) -> Option<Entity> {
    (entity != AckeeEntity::default()).then_some(Entity(entity))
}

/// A point a road goes through.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RoadPoint {
    pub position: Vec3,
    /// How far its right side is turned up, in radians.
    pub bank: f32,
}

impl From<Vec3> for RoadPoint {
    fn from(position: Vec3) -> Self {
        Self {
            position,
            bank: 0.0,
        }
    }
}

/// What a road looks like cut across, and what holds it up and back.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadProfile {
    /// From left to right: metres from the middle, metres over the path, and which of the
    /// materials the strip from there to the next point wears.
    pub section: Vec<(f32, f32, u32)>,
    /// By slot; the engine's plain ones where there are fewer, or where one is 0.
    pub materials: Vec<MaterialRef>,
    /// The slot of its sides, walls, underside and supports.
    pub structure: u32,
    /// How thick a deck is.
    pub deck: f32,
    /// Metres over the ground past which the road is a deck.
    pub bridge_above: f32,
    /// Metres under the ground past which the hill is left as it is, for a tunnel.
    pub buried_below: f32,
    /// Metres between supports; none at 0.
    pub support_spacing: f32,
    pub support_width: f32,
    /// Level the ground under it first, `shoulder` metres past its edges and easing out over
    /// `falloff`, and clear its trees and grass.
    pub level_ground: bool,
    pub shoulder: f32,
    pub falloff: f32,
    pub collider: bool,
}

impl RoadProfile {
    /// A flat road `width` metres wide: its surface is slot 0 and its structure slot 1.
    pub fn flat(width: f32) -> Self {
        Self {
            section: vec![(-width * 0.5, 0.0, 0), (width * 0.5, 0.0, 0)],
            materials: Vec::new(),
            structure: 1,
            deck: 0.8,
            bridge_above: 3.0,
            buried_below: 8.0,
            support_spacing: 24.0,
            support_width: 1.5,
            level_ground: true,
            shoulder: 1.5,
            falloff: 8.0,
            collider: true,
        }
    }

    /// A road `width` metres wide between raised edges `edge` metres wide and `kerb` high: its
    /// surface is slot 0, its edges slot 1 and its structure slot 2.
    pub fn kerbed(width: f32, edge: f32, kerb: f32) -> Self {
        let half = width * 0.5;
        Self {
            section: vec![
                (-half - edge, kerb, 1),
                (-half, kerb, 1),
                (-half, 0.0, 0),
                (half, 0.0, 1),
                (half, kerb, 1),
                (half + edge, kerb, 1),
            ],
            structure: 2,
            ..Self::flat(width)
        }
    }
}

/// A rectangle of ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundArea {
    /// Its middle; `y` is not read.
    pub center: Vec3,
    /// Metres along its own X and Z.
    pub size: Vec2,
    /// Its turn about Y, in radians.
    pub yaw: f32,
    /// The steepest that is not too steep, in radians.
    pub max_slope: f32,
    /// How high over its highest ground it must be clear of `blockers`; not looked at when 0.
    pub clearance: f32,
    pub blockers: LayerMask,
    /// A thing that does not block it, such as the one being placed.
    pub ignore: Option<Entity>,
}

impl GroundArea {
    /// An area `size` metres across round `center`, clear 3 metres up and no steeper than 15
    /// degrees.
    pub fn new(center: Vec3, size: Vec2, yaw: f32) -> Self {
        Self {
            center,
            size,
            yaw,
            max_slope: 15f32.to_radians(),
            clearance: 3.0,
            blockers: LayerMask(u32::MAX),
            ignore: None,
        }
    }

    fn raw(&self) -> AckeeGroundArea {
        AckeeGroundArea {
            struct_size: size_of::<AckeeGroundArea>() as u32,
            layer_mask: self.blockers.0,
            center: raw(self.center),
            yaw: self.yaw,
            size: AckeeVec2 {
                x: self.size.x,
                y: self.size.y,
            },
            max_slope: self.max_slope,
            clearance: self.clearance,
            ignore: self.ignore.map_or_else(Default::default, |e| e.0),
        }
    }
}

/// What [`Context::terrain_buildable`] found.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GroundReport {
    pub off_terrain: bool,
    pub too_steep: bool,
    pub under_water: bool,
    pub over_hole: bool,
    pub out_of_bounds: bool,
    /// Something that stands in it.
    pub blocked_by: Option<Entity>,
    /// World heights of its ground.
    pub lowest: f32,
    pub highest: f32,
    pub mean: f32,
    /// Its steepest, in radians.
    pub slope: f32,
}

impl GroundReport {
    /// Nothing stands against building on it.
    pub fn is_clear(&self) -> bool {
        !(self.off_terrain
            || self.too_steep
            || self.under_water
            || self.over_hole
            || self.out_of_bounds)
            && self.blocked_by.is_none()
    }
}

/// Where a heightmap goes ([`Context::terrain_import_heightmap`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightmapPlacement {
    /// Its middle. `y` is the height ground at the image's sea level gets.
    pub center: Vec3,
    /// Metres it covers along X and Z.
    pub size: Vec2,
    /// Metres from the image's darkest to its brightest.
    pub scale: f32,
    /// The value, 0 (darkest) to 1 (brightest), that is sea level.
    pub sea_level: f32,
    /// Metres at its edge over which it eases into the ground that is there.
    pub falloff: f32,
    pub clear: TerrainClear,
    /// A RAW file's width and height; square for `None`.
    pub raw_size: Option<(u32, u32)>,
    /// The values of a float image that are darkest and brightest.
    pub range: (f32, f32),
}

impl HeightmapPlacement {
    pub fn new(center: Vec3, size: Vec2, scale: f32) -> Self {
        Self {
            center,
            size,
            scale,
            sea_level: 0.0,
            falloff: 0.0,
            clear: TerrainClear::NONE,
            raw_size: None,
            range: (0.0, 1.0),
        }
    }
}

/// A grid of a game's values over the world ([`Context::overlay_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayGrid<'a> {
    /// Cells along X and Z.
    pub columns: u32,
    pub rows: u32,
    /// The corner with the least X and Z; `y` is not read.
    pub origin: Vec3,
    /// Metres along a cell's side.
    pub cell: f32,
    /// A value to a cell, along X and then Z; not a number for a cell left as it is.
    pub values: &'a [f32],
    /// The colours from `low` to `high`, evenly spaced, 1 to 64 of them.
    pub colors: &'a [Color],
    pub low: f32,
    pub high: f32,
    /// Blend values between cells.
    pub smooth: bool,
    /// The world heights it tints between, such as a layer of pipes seen with
    /// [`Context::terrain_set_xray`]; all heights for `None`.
    pub heights: Option<(f32, f32)>,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.62 calls.
    pub fn has_world_building(&self) -> bool {
        self.api().abi_minor >= ACKEE_WORLD_EDITING_MINOR
    }

    /// Builds a road through `points`, a smooth curve, on the ground as it is or, with
    /// `level_ground`, on a bed it makes first. Where it is near the ground its sides go down
    /// into it and ground standing higher beside it is held back by a wall; further up than
    /// `bridge_above` it is a deck on supports that reach the ground or the bed of the water.
    ///
    /// `None` for fewer than 2 points or more than 4,096, a bend tighter than it is wide, a
    /// section that is not from left to right or has more than 64 points, a path that leaves the
    /// world's bounds, in a parallel tick, and on an older host.
    pub fn road_build(&mut self, points: &[RoadPoint], profile: &RoadProfile) -> Option<Entity> {
        if !self.has_world_building() {
            return None;
        }
        let path: Vec<AckeeRoadPoint> = (points.iter())
            .map(|p| AckeeRoadPoint {
                position: raw(p.position),
                bank: p.bank,
            })
            .collect();
        let section: Vec<AckeeRoadSectionPoint> = (profile.section.iter())
            .map(|&(offset, height, slot)| AckeeRoadSectionPoint {
                offset,
                height,
                slot,
            })
            .collect();
        let materials: Vec<u32> = profile.materials.iter().map(|m| m.0).collect();
        let desc = AckeeRoadDesc {
            struct_size: size_of::<AckeeRoadDesc>() as u32,
            flags: road_flags(profile.collider, profile.level_ground),
            structure_slot: profile.structure,
            deck: profile.deck,
            bridge_above: profile.bridge_above,
            buried_below: profile.buried_below,
            support_spacing: profile.support_spacing,
            support_width: profile.support_width,
            shoulder: profile.shoulder,
            falloff: profile.falloff,
        };
        some(host_call!(
            self,
            road_build,
            path.as_ptr(),
            u32::try_from(path.len()).ok()?,
            section.as_ptr(),
            u32::try_from(section.len()).ok()?,
            materials.as_ptr(),
            u32::try_from(materials.len()).ok()?,
            &desc
        ))
    }

    /// Joins the nearest ends of 2 to 16 roads that stop short of each other. It paves from the
    /// strips of each whose slot is `surface` and carries what is outside them round its corners.
    /// `materials` are the paving's, the edges' and the stop lines'; the lines are `line` metres
    /// wide, none at 0. With `level_ground` the ground under it is levelled first.
    pub fn road_junction_build(
        &mut self,
        roads: &[Entity],
        materials: &[MaterialRef],
        surface: u32,
        line: f32,
        level_ground: bool,
    ) -> Option<Entity> {
        if !self.has_world_building() {
            return None;
        }
        let roads: Vec<AckeeEntity> = roads.iter().map(|e| e.0).collect();
        let materials: Vec<u32> = materials.iter().map(|m| m.0).collect();
        some(host_call!(
            self,
            road_junction_build,
            roads.as_ptr(),
            u32::try_from(roads.len()).ok()?,
            materials.as_ptr(),
            u32::try_from(materials.len()).ok()?,
            surface,
            line,
            road_flags(true, level_ground)
        ))
    }

    /// Lays a heightmap image on the ground: a PNG, TIFF, EXR or RAW file among the assets. True
    /// when any ground changed; a file that cannot be read is logged.
    pub fn terrain_import_heightmap(&mut self, path: &str, at: &HeightmapPlacement) -> bool {
        let (raw_width, raw_height) = at.raw_size.unwrap_or((0, 0));
        let desc = AckeeHeightmapDesc {
            struct_size: size_of::<AckeeHeightmapDesc>() as u32,
            flags: at.clear.0,
            center: raw(at.center),
            size: AckeeVec2 {
                x: at.size.x,
                y: at.size.y,
            },
            scale: at.scale,
            sea_level: at.sea_level,
            falloff: at.falloff,
            raw_width,
            raw_height,
            range_low: at.range.0,
            range_high: at.range.1,
        };
        self.has_world_building()
            && host_call!(
                self,
                terrain_import_heightmap,
                path.as_ptr().cast(),
                path.len(),
                &desc
            )
    }

    /// Looks over ground to build on. It changes nothing. `None` for an area with no size or a
    /// value that is not finite, and on an older host.
    pub fn terrain_buildable(&self, area: &GroundArea) -> Option<GroundReport> {
        let sound = [area.size.x, area.size.y]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
            && [
                area.center.x,
                area.center.z,
                area.yaw,
                area.max_slope,
                area.clearance,
            ]
            .iter()
            .all(|v| v.is_finite());
        if !self.has_world_building() || !sound {
            return None;
        }
        // What stays if the host refuses: off every terrain.
        let mut out = AckeeGroundReport {
            flags: ACKEE_GROUND_OFF_TERRAIN,
            ..Default::default()
        };
        let desc = area.raw();
        host_call!(self, terrain_buildable, &desc, &mut out);
        let has = |flag: u32| out.flags & flag != 0;
        Some(GroundReport {
            off_terrain: has(ACKEE_GROUND_OFF_TERRAIN),
            too_steep: has(ACKEE_GROUND_STEEP),
            under_water: has(ACKEE_GROUND_UNDER_WATER),
            over_hole: has(ACKEE_GROUND_HOLE),
            out_of_bounds: has(ACKEE_GROUND_OUT_OF_BOUNDS),
            blocked_by: some(out.blocked_by),
            lowest: out.lowest,
            highest: out.highest,
            mean: out.mean,
            slope: out.slope,
        })
    }

    /// Levels an area to the world height `height`, such as its report's `mean`, easing back to
    /// the ground round it over `falloff` metres. True when any ground changed.
    pub fn terrain_level_area(
        &mut self,
        area: &GroundArea,
        height: f32,
        falloff: f32,
        clear: TerrainClear,
    ) -> bool {
        let desc = area.raw();
        self.has_world_building()
            && host_call!(self, terrain_level_area, &desc, height, falloff, clear.0)
    }

    /// Gives the overlay `name` its grid. It is seen once [`Context::overlay_show`] shows it.
    pub fn overlay_set(&mut self, name: &str, grid: &OverlayGrid<'_>) -> bool {
        let (bottom, top) = grid.heights.unwrap_or((0.0, 0.0));
        let desc = AckeeOverlayDesc {
            struct_size: size_of::<AckeeOverlayDesc>() as u32,
            flags: if grid.smooth { ACKEE_OVERLAY_SMOOTH } else { 0 },
            columns: grid.columns,
            rows: grid.rows,
            origin: raw(grid.origin),
            cell: grid.cell,
            low: grid.low,
            high: grid.high,
            bottom,
            top,
        };
        let colors: Vec<AckeeColor> = (grid.colors.iter())
            .map(|c| AckeeColor {
                r: c.r,
                g: c.g,
                b: c.b,
                a: c.a,
            })
            .collect();
        let (Ok(values), Ok(scale)) = (
            u32::try_from(grid.values.len()),
            u32::try_from(colors.len()),
        ) else {
            return false;
        };
        self.has_world_building()
            && host_call!(
                self,
                overlay_set,
                name.as_ptr().cast(),
                name.len(),
                &desc,
                grid.values.as_ptr(),
                values,
                colors.as_ptr(),
                scale
            )
    }

    /// Tints the world with one overlay, `opacity` 0 to 1, in place of the one shown before, or
    /// with none.
    pub fn overlay_show(&mut self, name: Option<&str>, opacity: f32) -> bool {
        let name = name.unwrap_or_default();
        self.has_world_building()
            && host_call!(
                self,
                overlay_show,
                name.as_ptr().cast(),
                name.len(),
                opacity
            )
    }

    /// Forgets an overlay.
    pub fn overlay_remove(&mut self, name: &str) -> bool {
        self.has_world_building()
            && host_call!(self, overlay_remove, name.as_ptr().cast(), name.len())
    }

    /// Draws an overlay's scale on the screen this frame: its colours along `rect`, with what its
    /// two ends mean under them.
    pub fn overlay_legend(&mut self, rect: Rect, colors: &[Color], low: &str, high: &str) {
        match colors {
            [] => return,
            [one] => self.ui_rect(rect, *one),
            _ => {
                let width = rect.width / (colors.len() - 1) as f32;
                for (i, pair) in colors.windows(2).enumerate() {
                    let part = Rect {
                        x: rect.x + width * i as f32,
                        width,
                        ..rect
                    };
                    self.ui_linear_gradient(part, 0.0, pair[0], pair[1]);
                }
            }
        }
        let (size, y) = (rect.height.max(12.0), rect.y + rect.height + 4.0);
        let end = rect.x + rect.width;
        self.ui_text(Vec2::new(rect.x, y), size, low, Color::WHITE, Align::Left);
        self.ui_text(Vec2::new(end, y), size, high, Color::WHITE, Align::Right);
    }

    /// Says which part of the world gameplay may change, by the X and Z of two corners:
    /// terraforming stops at its edge, and a road, a tunnel or poured water outside it is
    /// refused. Call it again with another area to let the world grow; `None` lifts it.
    pub fn world_set_bounds(&mut self, bounds: Option<(Vec3, Vec3)>) -> bool {
        let (min, max) = bounds.unwrap_or_default();
        self.has_world_building() && host_call!(self, world_set_bounds, raw(min), raw(max))
    }

    /// The world's bounds, or `None` where it has none.
    pub fn world_bounds(&self) -> Option<(Vec3, Vec3)> {
        if !self.has_world_building() {
            return None;
        }
        let (mut min, mut max) = (AckeeVec3::default(), AckeeVec3::default());
        host_call!(self, world_bounds, &mut min, &mut max).then_some((
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, max.y, max.z),
        ))
    }
}

fn road_flags(collider: bool, level_ground: bool) -> u32 {
    let mut flags = 0;
    if !collider {
        flags |= ACKEE_ROAD_NO_COLLIDER;
    }
    if level_ground {
        flags |= ACKEE_ROAD_LEVEL_GROUND;
    }
    flags
}
