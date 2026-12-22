//! Texture helpers: color spaces, mip chains and what a texture's settings ask of its cook.
//!
//! Mip levels are built on the CPU with a 2×2 box filter, so both render tiers get them and
//! the result is the same on every platform (the filter uses integer arithmetic only). sRGB
//! color is averaged in linear light; data textures (normal, metallic-roughness and
//! occlusion maps) are averaged as stored. Sources with more than eight bits a channel build
//! their chains at their own precision instead (see [`crate::SourceImage`]).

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

/// The image file extensions a texture can have, lower case and without the dot: what
/// [`crate::load_texture`] decodes and what the cook turns into cooked textures. `.hdr` is not
/// here, because an equirectangular HDR image is a sky and cooks to an environment.
pub const TEXTURE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "exr", "tga", "tif", "tiff", "webp", "dds",
];

/// Whether `path` has one of the [`TEXTURE_EXTENSIONS`].
pub fn is_texture_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TEXTURE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// What a texture's settings file asks of it, beyond what its use in a material implies.
///
/// The default is a texture with no settings at all, which cooks exactly as textures always
/// have: [`crate::CookedTexture::cook_source`] with the default settings and an eight-bit
/// source is [`crate::CookedTexture::cook`], byte for byte.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextureProcessing {
    /// The largest the top level may be on either side. A larger texture loses its top mip
    /// levels until it fits, so what is left is exactly the chain it would have had.
    pub max_size: Option<u32>,
    /// What the texels are, when that is not what the material slot says.
    pub color_space: Option<ColorSpace>,
    pub compression: TextureCompression,
    pub mip_filter: MipFilter,
    /// Turns a DirectX normal map (green pointing down the texture) into the OpenGL one the
    /// engine and glTF read, by inverting green. Applied after `channels`.
    pub flip_green: bool,
    /// Where each output channel (red, green, blue, alpha) comes from, for a map packed in
    /// another order than the one the slot reads.
    pub channels: Option<[ChannelSource; 4]>,
    /// The alpha cutoff of the masked material the texture is for (Phase 75b): every mip
    /// level keeps the share of texels at or over it that the top level has, so foliage keeps
    /// its density at distance. `None` averages alpha like any other channel.
    pub alpha_coverage: Option<f32>,
}

// A cutoff is a finite number between 0 and 1 (settings files are checked), so equality is
// an equivalence.
impl Eq for TextureProcessing {}

impl TextureProcessing {
    /// Whether this is a texture with nothing said about it.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How a cooked texture is stored, as a settings file asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextureCompression {
    /// What its use implies: BC5 for a normal map, BC6H for a high dynamic range picture, BC7
    /// for everything else (see [`crate::TextureUsage::encoding`]).
    #[default]
    Auto,
    Bc7,
    Bc5,
    Bc6h,
    /// Every level as it is: RGBA8, or half floats for a high dynamic range source.
    Uncompressed,
    /// Opaque colour in half a byte a texel (Phase 75a).
    Bc1,
    /// One channel, red, in half a byte a texel (Phase 75a): a map every slot that uses it
    /// reads red from.
    Bc4,
    /// The smallest format the texture allows (Phase 75a): BC4 for a map every use reads red
    /// from (occlusion, height), BC1 for an opaque colour or data map whose top level BC1
    /// holds within [`crate::BC1_MIN_PSNR`], and otherwise `Auto`'s.
    Small,
}

/// How each mip level is made from the one above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MipFilter {
    /// The average of the 2×2 texels a texel covers, colour in linear light.
    #[default]
    Box,
    /// The top-left texel of the 2×2, as it is: pixel art, masks and ids, where an average
    /// is a value nobody painted.
    Nearest,
    /// A Kaiser-windowed sinc (Phase 75b, [`crate::mips`]): sharper levels than the box's,
    /// colour in linear light, and a normal map's vectors made unit length at every level.
    Kaiser,
}

/// Where an output channel's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelSource {
    Red,
    Green,
    Blue,
    Alpha,
    /// One minus the channel: roughness from a smoothness map, for one.
    InvertedRed,
    InvertedGreen,
    InvertedBlue,
    InvertedAlpha,
    Zero,
    One,
}

impl ChannelSource {
    /// The identity mapping, channel for channel.
    pub const IDENTITY: [Self; 4] = [Self::Red, Self::Green, Self::Blue, Self::Alpha];

    /// The value for a texel whose channels are `texel`, at a precision where `max` is one.
    pub(crate) fn pick<T>(self, texel: [T; 4], max: T) -> T
    where
        T: Copy + std::ops::Sub<Output = T> + Default,
    {
        match self {
            Self::Red => texel[0],
            Self::Green => texel[1],
            Self::Blue => texel[2],
            Self::Alpha => texel[3],
            Self::InvertedRed => max - texel[0],
            Self::InvertedGreen => max - texel[1],
            Self::InvertedBlue => max - texel[2],
            Self::InvertedAlpha => max - texel[3],
            Self::Zero => T::default(),
            Self::One => max,
        }
    }
}

impl ImageData {
    /// The next smaller mip level: half the size in each direction (rounded down, at least
    /// one texel), each texel the average of the 2×2 texels it covers. With an odd size the
    /// last row or column only contributes to the texels beside it.
    pub fn downsample(&self, space: ColorSpace) -> ImageData {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let decode = srgb_to_linear_table();
        let encode = linear_to_srgb_table();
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
                        encode[((sum + 2) / 4) as usize]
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
        self.mip_chain_with(space, MipFilter::Box)
    }

    /// [`ImageData::mip_chain`] with a choice of filter.
    pub fn mip_chain_with(&self, space: ColorSpace, filter: MipFilter) -> Vec<ImageData> {
        self.mip_chain_options(
            space,
            &crate::mips::MipOptions {
                filter,
                ..Default::default()
            },
        )
    }

    /// [`ImageData::mip_chain`] made as `options` say (Phase 75b). Plain options are the
    /// eight-bit integer box or nearest chain, byte for byte; anything else is built in
    /// floating point from this level (`mips::chain`) and each level rounded once.
    /// The top level is this image either way.
    pub fn mip_chain_options(
        &self,
        space: ColorSpace,
        options: &crate::mips::MipOptions,
    ) -> Vec<ImageData> {
        if !options.is_plain() {
            let top = crate::SourceImage::from(self.clone()).float_level(space);
            let mut levels = crate::mips::chain(top, options)
                .iter()
                .map(|level| level.to_rgba8(space))
                .collect::<Vec<_>>();
            levels[0] = self.clone();
            return levels;
        }
        let filter = options.filter;
        let mut levels = vec![self.clone()];
        while let Some(last) = levels.last()
            && (last.width > 1 || last.height > 1)
        {
            let next = match filter {
                MipFilter::Box | MipFilter::Kaiser => last.downsample(space),
                MipFilter::Nearest => last.downsample_nearest(),
            };
            levels.push(next);
        }
        levels
    }

    /// The next smaller mip level, each texel the top-left one of the 2×2 it covers.
    pub fn downsample_nearest(&self) -> ImageData {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let (column, row) = ((2 * x).min(self.width - 1), (2 * y).min(self.height - 1));
                rgba8.extend_from_slice(&self.pixel(column, row));
            }
        }
        ImageData {
            width,
            height,
            rgba8,
        }
    }
}

/// The table [`ImageData::downsample`] decodes sRGB bytes with, for the GPU path to use the
/// same one.
pub(crate) fn srgb_decode_table() -> &'static [u16; 256] {
    srgb_to_linear_table()
}

/// sRGB byte to linear intensity in 16-bit fixed point (0..=65535).
fn srgb_to_linear_table() -> &'static [u16; 256] {
    static TABLE: OnceLock<[u16; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|byte| (srgb_to_linear(byte as f64 / 255.0) * 65535.0).round() as u16)
    })
}

/// The sRGB transfer function, encoded value (0 to 1) to linear intensity.
pub(crate) fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Its inverse: linear intensity (clamped to 0 to 1) to the encoded value.
pub(crate) fn linear_to_srgb_value(linear: f64) -> f64 {
    let linear = linear.clamp(0.0, 1.0);
    if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// [`linear_to_srgb`] of every value.
fn linear_to_srgb_table() -> &'static [u8] {
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let decode = srgb_to_linear_table();
        (0..=65535)
            .map(|linear| linear_to_srgb(decode, linear))
            .collect()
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
