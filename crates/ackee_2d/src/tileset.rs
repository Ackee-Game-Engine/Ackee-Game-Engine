//! Tile sets: a sheet cut into tiles of one size, each with a collision shape, tags and an
//! optional animation, and the terrains that autotile.
//!
//! A tile set is a `*.tileset.ron` asset beside its sheet:
//!
//! ```ron
//! (
//!     sheet: "tiles.png",
//!     tile_size: (16, 16),
//!     columns: 8,
//!     count: 64,
//!     tiles: { 3: (collision: Full, tags: ["ground"]), 9: (animation: (frames: [9, 10, 11], fps: 6.0)) },
//!     terrains: [(name: "grass", rule: Blob, first: 16)],
//! )
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::autotile;

/// A tile's collision shape, in the tile's own space (0 to 1 on both axes, y down).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum TileCollision {
    /// Nothing collides.
    #[default]
    None,
    /// The whole tile. Neighbouring full tiles merge into one chain.
    Full,
    /// A convex polygon, as points in order.
    Polygon(Vec<[f32; 2]>),
}

/// A tile that shows other tiles in turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileAnimation {
    /// The tiles shown, in order.
    pub frames: Vec<u16>,
    /// Frames a second.
    pub fps: f32,
}

impl TileAnimation {
    /// The tile shown `seconds` into the animation.
    pub fn frame_at(&self, seconds: f64) -> u16 {
        if self.frames.is_empty() || self.fps <= 0.0 {
            return self.frames.first().copied().unwrap_or(0);
        }
        let index = (seconds * f64::from(self.fps)).floor() as i64;
        self.frames[index.rem_euclid(self.frames.len() as i64) as usize]
    }
}

/// What a tile is beyond its picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TileInfo {
    pub collision: TileCollision,
    pub tags: Vec<String>,
    pub animation: Option<TileAnimation>,
}

/// How a terrain chooses its tiles from its neighbours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutotileRule {
    /// 47 tiles from the eight neighbours ([`autotile::blob`]).
    Blob,
    /// 16 tiles from the four edge neighbours ([`autotile::wang`]).
    Wang,
}

impl AutotileRule {
    /// How many tiles the rule needs.
    pub fn tiles(self) -> u16 {
        match self {
            Self::Blob => 47,
            Self::Wang => 16,
        }
    }
}

/// A terrain painted by rule: its tiles are a run of the sheet laid out in the rule's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Terrain {
    pub name: String,
    pub rule: AutotileRule,
    /// The first of its tiles.
    pub first: u16,
}

impl Terrain {
    /// Whether `tile` is one of this terrain's.
    pub fn owns(&self, tile: u16) -> bool {
        (self.first..self.first + self.rule.tiles()).contains(&tile)
    }

    /// The tile for a neighbour mask.
    pub fn tile_for(&self, mask: u8) -> u16 {
        self.first
            + u16::from(match self.rule {
                AutotileRule::Blob => autotile::blob(mask),
                AutotileRule::Wang => autotile::wang(mask),
            })
    }
}

/// A tile set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileSet {
    /// The sheet, relative to the tile set's file.
    pub sheet: String,
    /// Texels a tile.
    pub tile_size: [u32; 2],
    /// Tiles a row of the sheet.
    pub columns: u32,
    /// Tiles in the sheet.
    pub count: u32,
    /// Texels between tiles and around the sheet.
    #[serde(default)]
    pub spacing: u32,
    #[serde(default)]
    pub margin: u32,
    /// A normal map in the sheet's layout (green up), relative to the tile set's file, which
    /// 2D lights shade the tiles by (Phase 58c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_sheet: Option<String>,
    /// What the tiles that are more than a picture are, by index.
    #[serde(default)]
    pub tiles: BTreeMap<u16, TileInfo>,
    #[serde(default)]
    pub terrains: Vec<Terrain>,
}

/// A tile set's file name suffix.
pub const TILESET_SUFFIX: &str = ".tileset.ron";

impl TileSet {
    pub fn parse(text: &str) -> Result<Self, String> {
        let set: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        set.validate()?;
        Ok(set)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a tile set serializes")
    }

    /// Everything a tile set must be for a map to use it.
    pub fn validate(&self) -> Result<(), String> {
        if self.tile_size[0] == 0 || self.tile_size[1] == 0 {
            return Err("tile_size must be at least 1 × 1".into());
        }
        if self.columns == 0 || self.count == 0 {
            return Err("a tile set needs columns and tiles".into());
        }
        if self.count > u32::from(u16::MAX) {
            return Err(format!("{} tiles is more than {}", self.count, u16::MAX));
        }
        for (&tile, info) in &self.tiles {
            if u32::from(tile) >= self.count {
                return Err(format!("tile {tile} is past the sheet's {}", self.count));
            }
            if let TileCollision::Polygon(points) = &info.collision
                && points.len() < 3
            {
                return Err(format!("tile {tile}'s polygon has fewer than three points"));
            }
            if let Some(animation) = &info.animation
                && let Some(frame) = animation
                    .frames
                    .iter()
                    .find(|&&f| u32::from(f) >= self.count)
            {
                return Err(format!(
                    "tile {tile}'s animation shows tile {frame}, past the sheet"
                ));
            }
        }
        for terrain in &self.terrains {
            if u32::from(terrain.first) + u32::from(terrain.rule.tiles()) > self.count {
                return Err(format!(
                    "terrain `{}` needs tiles {} to {}, past the sheet's {}",
                    terrain.name,
                    terrain.first,
                    terrain.first + terrain.rule.tiles() - 1,
                    self.count
                ));
            }
        }
        Ok(())
    }

    /// A tile's region of the sheet in texels: x, y, width, height.
    pub fn region(&self, tile: u16) -> [u32; 4] {
        let (column, row) = (
            u32::from(tile) % self.columns,
            u32::from(tile) / self.columns,
        );
        [
            self.margin + column * (self.tile_size[0] + self.spacing),
            self.margin + row * (self.tile_size[1] + self.spacing),
            self.tile_size[0],
            self.tile_size[1],
        ]
    }

    /// A tile's region as a UV rectangle (min u, min v, max u, max v) of a sheet this size.
    pub fn uv_rect(&self, tile: u16, sheet: [u32; 2]) -> [f32; 4] {
        let [x, y, w, h] = self.region(tile);
        let (sw, sh) = (sheet[0].max(1) as f32, sheet[1].max(1) as f32);
        [
            x as f32 / sw,
            y as f32 / sh,
            (x + w) as f32 / sw,
            (y + h) as f32 / sh,
        ]
    }

    pub fn info(&self, tile: u16) -> Option<&TileInfo> {
        self.tiles.get(&tile)
    }

    pub fn collision(&self, tile: u16) -> &TileCollision {
        static NONE: TileCollision = TileCollision::None;
        self.info(tile).map_or(&NONE, |info| &info.collision)
    }

    pub fn has_tag(&self, tile: u16, tag: &str) -> bool {
        self.info(tile)
            .is_some_and(|info| info.tags.iter().any(|t| t == tag))
    }

    pub fn terrain(&self, name: &str) -> Option<&Terrain> {
        self.terrains.iter().find(|t| t.name == name)
    }

    /// The terrain a tile belongs to.
    pub fn terrain_of(&self, tile: u16) -> Option<&Terrain> {
        self.terrains.iter().find(|t| t.owns(tile))
    }

    /// The tile shown for `tile` at `seconds`: itself, or its animation's frame.
    pub fn shown(&self, tile: u16, seconds: f64) -> u16 {
        match self.info(tile).and_then(|info| info.animation.as_ref()) {
            Some(animation) => animation.frame_at(seconds),
            None => tile,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> TileSet {
        TileSet::parse(
            r#"(
                sheet: "tiles.png",
                tile_size: (16, 16),
                columns: 8,
                count: 80,
                spacing: 1,
                margin: 2,
                tiles: {
                    3: (collision: Full, tags: ["ground"]),
                    9: (animation: Some((frames: [9, 10, 11], fps: 4.0))),
                },
                terrains: [(name: "grass", rule: Blob, first: 16)],
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn a_tile_set_reads_and_round_trips() {
        let set = set();
        assert_eq!(set.region(9), [2 + 17, 2 + 17, 16, 16]);
        assert!(set.has_tag(3, "ground"));
        assert_eq!(set.collision(3), &TileCollision::Full);
        assert_eq!(set.collision(4), &TileCollision::None);
        assert_eq!(set.shown(9, 0.6), 11);
        assert_eq!(set.shown(9, 0.8), 9);
        assert_eq!(set.terrain_of(20).unwrap().name, "grass");
        assert_eq!(TileSet::parse(&set.to_ron()).unwrap(), set);
    }

    #[test]
    fn a_terrain_past_the_sheet_is_refused() {
        let mut set = set();
        set.terrains[0].first = 40;
        assert!(set.validate().unwrap_err().contains("past the sheet"));
    }
}
