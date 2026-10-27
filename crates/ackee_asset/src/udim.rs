//! UDIM texture sets (Phase 75d): a hero asset's maps painted as tiles of UV space, one image
//! a tile, the way Mari, Substance Painter and Blender write them.
//!
//! A material names the set by its pattern, `textures/hero_albedo.<UDIM>.png`, and the tiles are
//! the files with the tile's number in its place: `hero_albedo.1001.png` for UV square
//! (0..1, 0..1), `1002` the square to its right, `1011` the one above. Ten tiles make a row,
//! and this reads up to ten rows (1001 to 1100).
//!
//! The engine draws a set as **one atlas**: the tiles laid out in a grid the size of the
//! columns and rows used, top row the highest, so the texture is one binding like any other
//! and every tier draws it. The mesh's UVs are left as they are and the material's texture
//! transform takes them to the atlas: `u / columns` across, and `(v + rows - 1) / rows` down,
//! with v as glTF has it (down the image: tile row `r` is v from `-r` to `1 - r`). A box mip
//! chain of the atlas is the tiles' own chains side by side, since no 2×2 average straddles a
//! tile edge while a tile is more than one texel wide; only bilinear filtering right on an
//! edge reads half a texel of the neighbour, where a tile of its own would have clamped.
//!
//! Tiles must all be one size. A tile missing inside the grid is filled with black.

use std::path::{Path, PathBuf};

use crate::mesh::ImageData;
use crate::{SourceImage, TextureTransform};

/// What stands for the tile number in a set's name.
pub const UDIM_TOKEN: &str = "<UDIM>";

/// The first tile.
pub const FIRST_TILE: u32 = 1001;

/// The last tile looked for: ten rows of ten.
pub const LAST_TILE: u32 = 1100;

/// Whether `name` is a UDIM set's pattern.
pub fn is_udim(name: &str) -> bool {
    name.contains(UDIM_TOKEN)
}

/// The file of tile `tile` of the set `pattern`.
pub fn tile_path(pattern: &Path, tile: u32) -> PathBuf {
    PathBuf::from(
        pattern
            .to_string_lossy()
            .replace(UDIM_TOKEN, &tile.to_string()),
    )
}

/// The column (0 to 9) and row (0 up) of a tile.
pub fn tile_position(tile: u32) -> (u32, u32) {
    let index = tile - FIRST_TILE;
    (index % 10, index / 10)
}

/// How a set's tiles are laid out in its atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdimLayout {
    pub columns: u32,
    pub rows: u32,
}

impl UdimLayout {
    /// The grid that holds `tiles`.
    pub fn of(tiles: &[u32]) -> Option<Self> {
        let columns = tiles.iter().map(|&t| tile_position(t).0 + 1).max()?;
        let rows = tiles.iter().map(|&t| tile_position(t).1 + 1).max()?;
        Some(Self { columns, rows })
    }

    /// What takes a mesh's UDIM coordinates to the atlas, as a material's texture transform.
    pub fn transform(&self) -> TextureTransform {
        let (columns, rows) = (self.columns as f32, self.rows as f32);
        TextureTransform {
            offset: [0.0, (rows - 1.0) / rows],
            rotation: 0.0,
            scale: [1.0 / columns, 1.0 / rows],
        }
    }

    /// Where tile `tile`'s top-left texel goes in an atlas of `width` × `height` tiles.
    fn origin(&self, tile: u32, (width, height): (u32, u32)) -> (u32, u32) {
        let (column, row) = tile_position(tile);
        (column * width, (self.rows - 1 - row) * height)
    }

    /// The layout as the cook stores it beside the atlas: `columns rows`.
    pub fn to_text(&self) -> String {
        format!("{} {}\n", self.columns, self.rows)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace().map(str::parse::<u32>);
        let (Some(Ok(columns)), Some(Ok(rows)), None) = (words.next(), words.next(), words.next())
        else {
            return None;
        };
        (columns > 0 && rows > 0 && columns <= 10).then_some(Self { columns, rows })
    }
}

/// The name of the side file the cook writes the layout of the atlas `pattern` into.
pub fn layout_name(pattern: &str) -> String {
    format!("{pattern}.udim")
}

/// The tiles of `pattern` that `exists` finds, in order.
pub fn find_tiles(pattern: &Path, exists: impl Fn(&Path) -> bool) -> Vec<u32> {
    (FIRST_TILE..=LAST_TILE)
        .filter(|&tile| exists(&tile_path(pattern, tile)))
        .collect()
}

/// The tiles laid out as one atlas, top row the highest. Every tile must be the same size.
pub fn pack(tiles: &[(u32, SourceImage)]) -> Result<(SourceImage, UdimLayout), String> {
    let numbers: Vec<u32> = tiles.iter().map(|(n, _)| *n).collect();
    let layout = UdimLayout::of(&numbers).ok_or("a UDIM set needs at least one tile")?;
    let (_, first) = &tiles[0];
    let size = (first.width, first.height);
    for (number, tile) in tiles {
        if (tile.width, tile.height) != size {
            return Err(format!(
                "tile {number} is {}x{}, but tile {} is {}x{}: a set's tiles are one size",
                tile.width, tile.height, tiles[0].0, size.0, size.1
            ));
        }
        if !(FIRST_TILE..=LAST_TILE).contains(number) {
            return Err(format!("tile {number} is outside 1001 to 1100"));
        }
    }
    let (width, height) = (size.0 * layout.columns, size.1 * layout.rows);
    // Placed as they are: 8-bit tiles make an 8-bit atlas, so an atlas of them cooks byte for
    // byte as the same picture made by hand would; 16-bit and floating-point tiles keep theirs.
    let texel_count = (width * height * 4) as usize;
    let mixed = || "a set's tiles are one format: all 8-bit, all 16-bit or all floating point";
    let texels = match &first.texels {
        crate::SourceTexels::Rgba8(_) => {
            let mut atlas = vec![0u8; texel_count];
            for (number, tile) in tiles {
                let crate::SourceTexels::Rgba8(texels) = &tile.texels else {
                    return Err(mixed().into());
                };
                blit(
                    &mut atlas,
                    width,
                    texels,
                    size,
                    layout.origin(*number, size),
                    4,
                );
            }
            crate::SourceTexels::Rgba8(atlas)
        }
        crate::SourceTexels::Rgba16(_) => {
            let mut atlas = vec![0u16; texel_count];
            for (number, tile) in tiles {
                let crate::SourceTexels::Rgba16(texels) = &tile.texels else {
                    return Err(mixed().into());
                };
                blit(
                    &mut atlas,
                    width,
                    texels,
                    size,
                    layout.origin(*number, size),
                    4,
                );
            }
            crate::SourceTexels::Rgba16(atlas)
        }
        crate::SourceTexels::Rgba32F(_) => {
            let mut atlas = vec![0.0f32; texel_count];
            for (number, tile) in tiles {
                let crate::SourceTexels::Rgba32F(texels) = &tile.texels else {
                    return Err(mixed().into());
                };
                blit(
                    &mut atlas,
                    width,
                    texels,
                    size,
                    layout.origin(*number, size),
                    4,
                );
            }
            crate::SourceTexels::Rgba32F(atlas)
        }
    };
    Ok((
        SourceImage {
            width,
            height,
            texels,
        },
        layout,
    ))
}

/// The eight-bit atlas of eight-bit tiles, for callers that have [`ImageData`].
pub fn pack_images(tiles: &[(u32, ImageData)]) -> Result<(ImageData, UdimLayout), String> {
    let sources: Vec<(u32, SourceImage)> = tiles
        .iter()
        .map(|(n, image)| (*n, SourceImage::from(image.clone())))
        .collect();
    let (atlas, layout) = pack(&sources)?;
    Ok((atlas.into_rgba8(crate::ColorSpace::Linear), layout))
}

fn blit<T: Copy>(
    atlas: &mut [T],
    atlas_width: u32,
    tile: &[T],
    (width, height): (u32, u32),
    (x0, y0): (u32, u32),
    channels: usize,
) {
    let row = width as usize * channels;
    for y in 0..height as usize {
        let to = ((y0 as usize + y) * atlas_width as usize + x0 as usize) * channels;
        atlas[to..to + row].copy_from_slice(&tile[y * row..(y + 1) * row]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(value: u8) -> ImageData {
        ImageData {
            width: 4,
            height: 2,
            rgba8: [value, value, value, 255].repeat(8),
        }
    }

    #[test]
    fn tiles_lay_out_with_the_top_row_highest() {
        let (atlas, layout) =
            pack_images(&[(1001, solid(10)), (1002, solid(20)), (1011, solid(30))]).unwrap();
        assert_eq!(
            layout,
            UdimLayout {
                columns: 2,
                rows: 2
            }
        );
        assert_eq!((atlas.width, atlas.height), (8, 4));
        // Row 1 (v up) is the image's top.
        assert_eq!(atlas.pixel(0, 0)[0], 30);
        assert_eq!(atlas.pixel(5, 0)[0], 0, "1012 is missing: black");
        assert_eq!(atlas.pixel(0, 3)[0], 10);
        assert_eq!(atlas.pixel(7, 3)[0], 20);
    }

    #[test]
    fn the_transform_takes_each_tile_to_its_place() {
        let layout = UdimLayout {
            columns: 2,
            rows: 2,
        };
        let t = layout.transform();
        // Tile 1001's corners (glTF v: 0 at its top, 1 at its bottom) to the bottom-left
        // quarter of the atlas; tile 1012's (v from -1 to 0) to the top-right.
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
        assert!(near(t.apply([0.0, 0.0]), [0.0, 0.5]));
        assert!(near(t.apply([1.0, 1.0]), [0.5, 1.0]));
        assert!(near(t.apply([1.0, -1.0]), [0.5, 0.0]));
        assert!(near(t.apply([2.0, 0.0]), [1.0, 0.5]));
        assert_eq!(UdimLayout::parse(&layout.to_text()), Some(layout));
        assert_eq!(UdimLayout::parse("2"), None);
    }

    #[test]
    fn names_and_sizes() {
        let pattern = Path::new("textures/hero.<UDIM>.png");
        assert!(is_udim("textures/hero.<UDIM>.png"));
        assert_eq!(
            tile_path(pattern, 1012),
            Path::new("textures/hero.1012.png")
        );
        assert_eq!(tile_position(1012), (1, 1));
        let found = find_tiles(pattern, |p| p.to_string_lossy().ends_with("1001.png"));
        assert_eq!(found, [1001]);
        let big = ImageData {
            width: 8,
            height: 2,
            rgba8: vec![0; 64],
        };
        assert!(pack_images(&[(1001, solid(1)), (1002, big)]).is_err());
        assert!(pack_images(&[]).is_err());
    }
}
