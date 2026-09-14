//! Texture helpers: color spaces and mip chains.
//!
//! Mip levels are built on the CPU with a 2×2 box filter, so both render tiers get them and
//! the result is the same on every platform (the filter uses integer arithmetic only). sRGB
//! color is averaged in linear light; data textures (normal, metallic-roughness and
//! occlusion maps) are averaged as stored.

use std::sync::OnceLock;

use crate::mesh::ImageData;

/// How the bytes of an image are interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// sRGB-encoded color: base color and emissive maps, sprites, UI images.
    Srgb,
    /// Linear data: normal, metallic-roughness and occlusion maps.
    Linear,
}

/// The number of mip levels in a full chain for a texture of this size, down to 1×1.
pub fn mip_level_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

impl ImageData {
    /// The next smaller mip level: half the size in each direction (rounded down, at least
    /// one texel), each texel the average of the 2×2 texels it covers. With an odd size the
    /// last row or column only contributes to the texels beside it.
    pub fn downsample(&self, space: ColorSpace) -> ImageData {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let decode = srgb_to_linear_table();
        let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let rows = [2 * y, (2 * y + 1).min(self.height - 1)];
            for x in 0..width {
                let columns = [2 * x, (2 * x + 1).min(self.width - 1)];
                let texels = rows.map(|row| columns.map(|column| self.pixel(column, row)));
                let texels = texels.as_flattened();
                for channel in 0..4 {
                    let value = if space == ColorSpace::Srgb && channel < 3 {
                        let sum: u32 = texels
                            .iter()
                            .map(|t| u32::from(decode[usize::from(t[channel])]))
                            .sum();
                        linear_to_srgb(decode, (sum + 2) / 4)
                    } else {
                        let sum: u32 = texels.iter().map(|t| u32::from(t[channel])).sum();
                        ((sum + 2) / 4) as u8
                    };
                    rgba8.push(value);
                }
            }
        }
        ImageData {
            width,
            height,
            rgba8,
        }
    }

    /// This image followed by every smaller mip level, down to 1×1.
    pub fn mip_chain(&self, space: ColorSpace) -> Vec<ImageData> {
        let mut levels = vec![self.clone()];
        while let Some(last) = levels.last()
            && (last.width > 1 || last.height > 1)
        {
            let next = last.downsample(space);
            levels.push(next);
        }
        levels
    }
}

/// sRGB byte to linear intensity in 16-bit fixed point (0..=65535).
fn srgb_to_linear_table() -> &'static [u16; 256] {
    static TABLE: OnceLock<[u16; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|byte| {
            let c = byte as f64 / 255.0;
            let linear = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
            (linear * 65535.0).round() as u16
        })
    })
}

/// The sRGB byte whose linear value is nearest `linear` (16-bit fixed point).
fn linear_to_srgb(table: &[u16; 256], linear: u32) -> u8 {
    let above = table.partition_point(|&v| u32::from(v) < linear);
    if above == 0 {
        return 0;
    }
    if above == 256 {
        return 255;
    }
    let (low, high) = (u32::from(table[above - 1]), u32::from(table[above]));
    if linear - low <= high - linear {
        (above - 1) as u8
    } else {
        above as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, texels: &[[u8; 4]]) -> ImageData {
        ImageData {
            width,
            height,
            rgba8: texels.as_flattened().to_vec(),
        }
    }

    #[test]
    fn level_counts_reach_one_texel() {
        assert_eq!(mip_level_count(1, 1), 1);
        assert_eq!(mip_level_count(2, 1), 2);
        assert_eq!(mip_level_count(256, 256), 9);
        assert_eq!(mip_level_count(300, 20), 9);
        let chain = image(5, 3, &[[9; 4]; 15]).mip_chain(ColorSpace::Srgb);
        let sizes: Vec<_> = chain.iter().map(|l| (l.width, l.height)).collect();
        assert_eq!(sizes, [(5, 3), (2, 1), (1, 1)]);
        assert_eq!(chain.len() as u32, mip_level_count(5, 3));
        assert!(chain.iter().all(|l| l.rgba8.iter().all(|&v| v == 9)));
    }

    #[test]
    fn srgb_color_averages_in_linear_light() {
        let black_white = image(2, 1, &[[0, 0, 0, 0], [255, 255, 255, 255]]);
        let srgb = black_white.downsample(ColorSpace::Srgb);
        // Half intensity in linear light is 188 in sRGB; alpha averages as stored.
        assert_eq!(srgb.rgba8, [188, 188, 188, 128]);
        let linear = black_white.downsample(ColorSpace::Linear);
        assert_eq!(linear.rgba8, [128, 128, 128, 128]);
    }

    #[test]
    fn encoding_round_trips_every_byte() {
        let table = srgb_to_linear_table();
        for byte in 0..=255u8 {
            assert_eq!(
                linear_to_srgb(table, u32::from(table[usize::from(byte)])),
                byte
            );
        }
    }
}
