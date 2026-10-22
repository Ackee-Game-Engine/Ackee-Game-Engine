//! Sprite atlases, packed at cook time: sprites referenced by name, packed per scene or
//! folder onto pages with padding between them and their edge texels extruded into it, so a
//! filtered sample at a sprite's edge never reads its neighbour.
//!
//! Packing is shelf by shelf, tallest first, ties by width and then name, so the same sprites
//! always give the same atlas.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A sprite to pack: its name and its RGBA8 texels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

/// Where a sprite went.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AtlasEntry {
    pub page: u32,
    /// Its texels on the page: x, y, width, height (the padding is outside them).
    pub rect: [u32; 4],
    /// The same as a UV rectangle of the page: min u, min v, max u, max v.
    pub uv_rect: [f32; 4],
}

/// How to pack.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtlasSettings {
    /// The largest page, on a side.
    pub max_size: u32,
    /// Texels between sprites and around the page's edge.
    pub padding: u32,
    /// Texels of each sprite's edge copied outward into its padding (at most the padding).
    pub extrude: u32,
}

impl Default for AtlasSettings {
    fn default() -> Self {
        Self {
            max_size: 2048,
            padding: 2,
            extrude: 1,
        }
    }
}

/// A packed atlas: its pages' sizes and texels, and where each sprite is.
#[derive(Debug, Clone, PartialEq)]
pub struct Atlas {
    pub pages: Vec<([u32; 2], Vec<u8>)>,
    pub entries: BTreeMap<String, AtlasEntry>,
}

/// Packs `sprites` into as few pages as fit. A sprite larger than a page is an error.
pub fn pack(sprites: &[SpriteImage], settings: AtlasSettings) -> Result<Atlas, String> {
    let pad = settings.padding;
    let max = settings.max_size;
    let mut order: Vec<&SpriteImage> = sprites.iter().collect();
    order.sort_by(|a, b| (b.height, b.width, &a.name).cmp(&(a.height, a.width, &b.name)));
    for (i, s) in order.iter().enumerate() {
        if s.rgba8.len() != s.width as usize * s.height as usize * 4 {
            return Err(format!(
                "`{}` is not {} × {} RGBA8",
                s.name, s.width, s.height
            ));
        }
        if i > 0 && order[i - 1].name == s.name {
            return Err(format!("`{}` is packed twice", s.name));
        }
        if s.width + 2 * pad > max || s.height + 2 * pad > max {
            return Err(format!(
                "`{}` ({} × {}) does not fit a {max} page with {pad} padding",
                s.name, s.width, s.height
            ));
        }
    }
    // Shelves: (page, y, height, x so far).
    let mut placed: Vec<(&SpriteImage, u32, u32, u32)> = Vec::new();
    let mut page = 0;
    let (mut x, mut y, mut shelf) = (pad, pad, 0);
    for sprite in order {
        if x + sprite.width + pad > max {
            x = pad;
            y += shelf + pad;
            shelf = 0;
        }
        if y + sprite.height + pad > max {
            page += 1;
            x = pad;
            y = pad;
            shelf = 0;
        }
        placed.push((sprite, page, x, y));
        x += sprite.width + pad;
        shelf = shelf.max(sprite.height);
    }
    // Each page as small as its sprites need, rounded to a power of two.
    let mut sizes = vec![[1u32, 1u32]; page as usize + 1];
    for &(s, p, x, y) in &placed {
        let size = &mut sizes[p as usize];
        size[0] = size[0].max((x + s.width + pad).next_power_of_two().min(max));
        size[1] = size[1].max((y + s.height + pad).next_power_of_two().min(max));
    }
    let mut pages: Vec<([u32; 2], Vec<u8>)> = sizes
        .iter()
        .map(|&[w, h]| ([w, h], vec![0; w as usize * h as usize * 4]))
        .collect();
    let mut entries = BTreeMap::new();
    let extrude = settings.extrude.min(pad) as i64;
    for &(s, p, x, y) in &placed {
        let ([w, h], texels) = &mut pages[p as usize];
        let (w, h) = (*w, *h);
        for dy in -extrude..s.height as i64 + extrude {
            for dx in -extrude..s.width as i64 + extrude {
                let (sx, sy) = (
                    dx.clamp(0, s.width as i64 - 1) as usize,
                    dy.clamp(0, s.height as i64 - 1) as usize,
                );
                let (px, py) = ((x as i64 + dx) as usize, (y as i64 + dy) as usize);
                let from = (sy * s.width as usize + sx) * 4;
                let to = (py * w as usize + px) * 4;
                texels[to..to + 4].copy_from_slice(&s.rgba8[from..from + 4]);
            }
        }
        entries.insert(
            s.name.clone(),
            AtlasEntry {
                page: p,
                rect: [x, y, s.width, s.height],
                uv_rect: [
                    x as f32 / w as f32,
                    y as f32 / h as f32,
                    (x + s.width) as f32 / w as f32,
                    (y + s.height) as f32 / h as f32,
                ],
            },
        );
    }
    Ok(Atlas { pages, entries })
}

impl Atlas {
    /// A sprite's texels read back from its page: what drawing it from the atlas shows.
    pub fn texels(&self, name: &str) -> Option<Vec<u8>> {
        let entry = self.entries.get(name)?;
        let ([w, _], page) = &self.pages[entry.page as usize];
        let [x, y, sw, sh] = entry.rect;
        let mut out = Vec::with_capacity(sw as usize * sh as usize * 4);
        for row in y..y + sh {
            let at = (row as usize * *w as usize + x as usize) * 4;
            out.extend_from_slice(&page[at..at + sw as usize * 4]);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(name: &str, width: u32, height: u32, seed: u8) -> SpriteImage {
        SpriteImage {
            name: name.into(),
            width,
            height,
            rgba8: (0..width * height * 4)
                .map(|i| (i as u8).wrapping_mul(seed))
                .collect(),
        }
    }

    #[test]
    fn packed_sprites_read_back_as_they_were_and_never_overlap() {
        let sprites: Vec<_> = (0..40)
            .map(|i| {
                sprite(
                    &format!("s{i}"),
                    8 + i * 3 % 37,
                    5 + i * 7 % 29,
                    i as u8 + 1,
                )
            })
            .collect();
        let atlas = pack(
            &sprites,
            AtlasSettings {
                max_size: 256,
                ..Default::default()
            },
        )
        .unwrap();
        for s in &sprites {
            assert_eq!(atlas.texels(&s.name).unwrap(), s.rgba8, "{}", s.name);
        }
        let entries: Vec<_> = atlas.entries.values().collect();
        for (i, a) in entries.iter().enumerate() {
            for b in &entries[i + 1..] {
                if a.page != b.page {
                    continue;
                }
                let apart = a.rect[0] + a.rect[2] + 2 <= b.rect[0]
                    || b.rect[0] + b.rect[2] + 2 <= a.rect[0]
                    || a.rect[1] + a.rect[3] + 2 <= b.rect[1]
                    || b.rect[1] + b.rect[3] + 2 <= a.rect[1];
                assert!(apart, "{a:?} and {b:?} are not padded apart");
            }
        }
        // The same sprites in another order give the same atlas.
        let mut shuffled = sprites.clone();
        shuffled.reverse();
        assert_eq!(
            pack(
                &shuffled,
                AtlasSettings {
                    max_size: 256,
                    ..Default::default()
                }
            )
            .unwrap(),
            atlas
        );
    }

    #[test]
    fn edges_are_extruded_into_the_padding() {
        let s = sprite("a", 4, 4, 3);
        let atlas = pack(std::slice::from_ref(&s), AtlasSettings::default()).unwrap();
        let entry = atlas.entries["a"];
        let ([w, _], page) = &atlas.pages[0];
        let at = |x: u32, y: u32| {
            let i = (y as usize * *w as usize + x as usize) * 4;
            page[i..i + 4].to_vec()
        };
        let [x, y, _, _] = entry.rect;
        assert_eq!(at(x - 1, y), at(x, y), "the left column copied out");
        assert_eq!(at(x, y - 1), at(x, y), "the top row copied out");
    }

    #[test]
    fn a_sprite_larger_than_a_page_is_refused() {
        assert!(
            pack(
                &[sprite("big", 300, 4, 1)],
                AtlasSettings {
                    max_size: 256,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}
