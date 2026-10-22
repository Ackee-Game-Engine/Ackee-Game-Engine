//! Nine-slice sprites: the four corners keep their size, the edges stretch along one axis and
//! the middle along both, so a panel or a button frame scales without blurring its border.

use serde::{Deserialize, Serialize};

/// The borders of a nine-slice, in texels of its image: left, top, right, bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NineSlice {
    pub borders: [f32; 4],
}

/// One of the nine quads: where it is in the sprite (x, y, width, height from its bottom-left,
/// y up) and which part of the texture it shows (min u, min v, max u, max v; v down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceQuad {
    pub rect: [f32; 4],
    pub uv_rect: [f32; 4],
}

impl NineSlice {
    /// The nine quads of a sprite `size` world units across showing `uv_rect` of a texture
    /// `texels` in size, with `units_per_texel` world units for each border texel. Borders
    /// wider than the sprite shrink in proportion so they still meet.
    pub fn quads(
        &self,
        size: [f32; 2],
        uv_rect: [f32; 4],
        texels: [f32; 2],
        units_per_texel: f32,
    ) -> Vec<SliceQuad> {
        let [l, t, r, b] = self.borders.map(|v| v.max(0.0));
        let fit = |a: f32, b: f32, extent: f32| {
            let total = (a + b) * units_per_texel;
            if total > extent && total > 0.0 {
                extent / total
            } else {
                1.0
            }
        };
        let (sx, sy) = (fit(l, r, size[0]), fit(t, b, size[1]));
        // Positions across (x) and up (y) at the slice lines.
        let xs = [
            0.0,
            l * units_per_texel * sx,
            size[0] - r * units_per_texel * sx,
            size[0],
        ];
        let ys = [
            0.0,
            b * units_per_texel * sy,
            size[1] - t * units_per_texel * sy,
            size[1],
        ];
        // Texture coordinates at the same lines (v down, so the bottom border is at max v).
        let (du, dv) = (
            (uv_rect[2] - uv_rect[0]) / texels[0].max(1.0),
            (uv_rect[3] - uv_rect[1]) / texels[1].max(1.0),
        );
        let us = [
            uv_rect[0],
            uv_rect[0] + l * du,
            uv_rect[2] - r * du,
            uv_rect[2],
        ];
        let vs = [
            uv_rect[3],
            uv_rect[3] - b * dv,
            uv_rect[1] + t * dv,
            uv_rect[1],
        ];
        let mut quads = Vec::with_capacity(9);
        for row in 0..3 {
            for column in 0..3 {
                let rect = [
                    xs[column],
                    ys[row],
                    xs[column + 1] - xs[column],
                    ys[row + 1] - ys[row],
                ];
                if rect[2] <= 0.0 || rect[3] <= 0.0 {
                    continue;
                }
                quads.push(SliceQuad {
                    rect,
                    uv_rect: [us[column], vs[row + 1], us[column + 1], vs[row]],
                });
            }
        }
        quads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_keep_their_size_as_the_sprite_stretches() {
        let slice = NineSlice {
            borders: [4.0, 4.0, 4.0, 4.0],
        };
        for size in [[1.0, 1.0], [10.0, 2.0]] {
            let quads = slice.quads(size, [0.0, 0.0, 1.0, 1.0], [16.0, 16.0], 0.1);
            assert_eq!(quads.len(), 9);
            let corner = quads[0];
            assert!((corner.rect[2] - 0.4).abs() < 1e-6 && (corner.rect[3] - 0.4).abs() < 1e-6);
            assert_eq!(corner.uv_rect, [0.0, 0.75, 0.25, 1.0], "bottom-left texels");
            let area: f32 = quads.iter().map(|q| q.rect[2] * q.rect[3]).sum();
            assert!(
                (area - size[0] * size[1]).abs() < 1e-5,
                "the quads tile the sprite"
            );
        }
    }

    #[test]
    fn borders_wider_than_the_sprite_shrink_to_meet() {
        let slice = NineSlice {
            borders: [8.0, 0.0, 8.0, 0.0],
        };
        let quads = slice.quads([1.0, 1.0], [0.0, 0.0, 1.0, 1.0], [16.0, 16.0], 0.1);
        assert_eq!(quads.len(), 2, "no middle column left");
        assert!((quads[0].rect[2] - 0.5).abs() < 1e-6);
    }
}
