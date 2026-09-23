//! Cooked textures: a full mip chain, block-compressed where that's possible.
//!
//! `ackee cook` stores material textures in this form. Color and data maps become BC7,
//! normal maps BC5 (X and Y only; shaders rebuild Z), high dynamic range pictures BC6H, and
//! anything else, or anything whose size isn't a multiple of 4, stays RGBA8 (or half floats)
//! with its mip chain. GPUs without BC support get the levels decoded on the CPU
//! ([`CookedTexture::decode_level`] and [`CookedTexture::decode_level_rgba16f`]).

use std::borrow::Cow;

use block_compression::half::f16;
use block_compression::{BC6HSettings, BC7Settings, CompressionVariant};

use crate::mesh::ImageData;
use crate::source_image::{FloatLevel, SourceImage};
use crate::texture::{ColorSpace, TextureCompression, TextureProcessing};

/// How the levels of a [`CookedTexture`] are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureEncoding {
    /// Uncompressed, 4 bytes per texel.
    Rgba8,
    /// BC7: RGBA, 1 byte per texel.
    Bc7,
    /// BC5: two channels (R and G), 1 byte per texel.
    Bc5,
    /// BC6H: RGB as unsigned half floats, linear light, 1 byte per texel. No alpha.
    Bc6h,
    /// Uncompressed half floats, linear light, 8 bytes per texel.
    Rgba16f,
}

impl TextureEncoding {
    fn variant(self) -> Option<CompressionVariant> {
        match self {
            Self::Rgba8 | Self::Rgba16f => None,
            Self::Bc7 => Some(CompressionVariant::BC7(BC7Settings::alpha_basic())),
            Self::Bc5 => Some(CompressionVariant::BC5),
            Self::Bc6h => Some(CompressionVariant::BC6H(BC6HSettings::basic())),
        }
    }

    /// Whether the levels are stored in 4×4 blocks.
    pub fn is_block_compressed(self) -> bool {
        self.variant().is_some()
    }

    /// Whether the texels are floating point: linear light that may go above one.
    pub fn is_float(self) -> bool {
        matches!(self, Self::Bc6h | Self::Rgba16f)
    }

    /// The stored size of a `width` × `height` level. Block-compressed levels cover whole
    /// 4×4 blocks.
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        match self.variant() {
            None if self == Self::Rgba16f => width as usize * height as usize * 8,
            None => width as usize * height as usize * 4,
            Some(variant) => variant.blocks_byte_size(width, height),
        }
    }
}

/// What a texture is used for, gathered from every material (and sprite) that uses it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextureUsage {
    /// A base color or emissive map (sRGB).
    pub color: bool,
    /// A normal map.
    pub normal: bool,
    /// A metallic-roughness or occlusion map (linear).
    pub data: bool,
    /// A sprite, particle or UI image, which loads its first level only.
    pub sprite: bool,
}

impl TextureUsage {
    pub fn merge(self, other: Self) -> Self {
        Self {
            color: self.color || other.color,
            normal: self.normal || other.normal,
            data: self.data || other.data,
            sprite: self.sprite || other.sprite,
        }
    }

    /// Whether a material samples the texture (and so it's worth cooking).
    pub fn is_material(self) -> bool {
        self.color || self.normal || self.data
    }

    /// The color space mips are averaged in.
    pub fn color_space(self) -> ColorSpace {
        if self.color && !self.normal {
            ColorSpace::Srgb
        } else {
            ColorSpace::Linear
        }
    }

    /// The encoding for a `width` × `height` texture: BC5 for normal maps only, BC7 for
    /// color and data maps, and RGBA8 for mixed normal and other uses, sprites (which must
    /// stay exact), sizes that aren't multiples of 4, or when compression is off.
    pub fn encoding(self, width: u32, height: u32, compress: bool) -> TextureEncoding {
        let blocks = width.is_multiple_of(4) && height.is_multiple_of(4);
        if !compress || !blocks || self.sprite || (self.normal && (self.color || self.data)) {
            TextureEncoding::Rgba8
        } else if self.normal {
            TextureEncoding::Bc5
        } else {
            TextureEncoding::Bc7
        }
    }
}

/// A texture with its full mip chain, ready to upload.
#[derive(Clone, PartialEq, Eq)]
pub struct CookedTexture {
    pub width: u32,
    pub height: u32,
    pub encoding: TextureEncoding,
    /// Level 0 first, down to 1×1, each [`TextureEncoding::level_bytes`] long.
    pub levels: Vec<Vec<u8>>,
}

impl std::fmt::Debug for CookedTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookedTexture")
            .field("size", &(self.width, self.height))
            .field("encoding", &self.encoding)
            .field("levels", &self.levels.len())
            .finish()
    }
}

impl CookedTexture {
    /// Builds the mip chain for `usage` and encodes every level.
    pub fn cook(image: &ImageData, usage: TextureUsage, compress: bool) -> Self {
        let encoding = usage.encoding(image.width, image.height, compress);
        let levels = image
            .mip_chain(usage.color_space())
            .iter()
            .map(|level| encode_level(level, encoding))
            .collect();
        Self {
            width: image.width,
            height: image.height,
            encoding,
            levels,
        }
    }

    /// Builds the mip chain of a source image as its settings ask, and encodes every level.
    ///
    /// The channels are rearranged (and a DirectX normal map's green turned over) first, on
    /// the stored values. An eight-bit source then takes exactly the path [`Self::cook`]
    /// does, so with default settings the two give the same bytes; a 16-bit or
    /// floating-point one builds its chain in floating point and rounds each level once, on
    /// its way to the encoder. A `max_size` drops the top levels until one fits, which is
    /// the texture the full chain would have been from that level down.
    pub fn cook_source(
        source: &SourceImage,
        usage: TextureUsage,
        processing: &TextureProcessing,
        compress: bool,
    ) -> Self {
        let remapped;
        let source = match processing.channels.is_some() || processing.flip_green {
            true => {
                remapped = source.remap(processing.channels, processing.flip_green);
                &remapped
            }
            false => source,
        };
        let skip = levels_over(source.width, source.height, processing.max_size);
        let (width, height) = mip_size(source.width, source.height, skip);
        let encoding = choose_encoding(source, usage, processing, (width, height), compress);
        // BC5 has no sRGB form, and two channels are never a colour: a map sent to it is data.
        let space = match (processing.color_space, encoding) {
            (Some(space), _) => space,
            (None, TextureEncoding::Bc5) => ColorSpace::Linear,
            (None, _) => usage.color_space(),
        };
        let filter = processing.mip_filter;
        let levels = if !source.is_high_precision() && !encoding.is_float() {
            source
                .to_rgba8(space)
                .mip_chain_with(space, filter)
                .iter()
                .skip(skip)
                .map(|level| encode_level(level, encoding))
                .collect()
        } else {
            source
                .float_level(space)
                .chain(filter)
                .iter()
                .skip(skip)
                .map(|level| match encoding.is_float() {
                    true => encode_float_level(level, encoding),
                    false => encode_level(&level.to_rgba8(space), encoding),
                })
                .collect()
        };
        Self {
            width,
            height,
            encoding,
            levels,
        }
    }

    /// This texture without the top levels that are larger than `max_size` on either side:
    /// how a tier with a smaller size limit loads it. A block-compressed texture whose new
    /// top level is not whole blocks is decoded, since a GPU cannot sample it as blocks.
    pub fn limited_to(&self, max_size: u32) -> Cow<'_, CookedTexture> {
        let last = self.levels.len().saturating_sub(1);
        let skip = levels_over(self.width, self.height, Some(max_size)).min(last);
        if skip == 0 {
            return Cow::Borrowed(self);
        }
        let (width, height) = self.level_size(skip);
        let whole_blocks = width.is_multiple_of(4) && height.is_multiple_of(4);
        let (encoding, levels) = match (self.encoding.is_block_compressed(), whole_blocks) {
            (true, false) if self.encoding.is_float() => (
                TextureEncoding::Rgba16f,
                (skip..self.levels.len())
                    .map(|level| self.decode_level_rgba16f(level))
                    .collect(),
            ),
            (true, false) => (
                TextureEncoding::Rgba8,
                (skip..self.levels.len())
                    .map(|level| self.decode_level(level).rgba8)
                    .collect(),
            ),
            _ => (self.encoding, self.levels[skip..].to_vec()),
        };
        Cow::Owned(CookedTexture {
            width,
            height,
            encoding,
            levels,
        })
    }

    /// The size of a mip level in texels.
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    /// A level as RGBA8. BC5 decodes to (R, G, 255, 255). The floating-point encodings are
    /// pictures in linear light, so they decode as sRGB colour, clamped to one.
    pub fn decode_level(&self, level: usize) -> ImageData {
        let (width, height) = self.level_size(level);
        let data = &self.levels[level];
        if self.encoding.is_float() {
            let texels = self.decode_level_f32(level);
            return FloatLevel {
                width,
                height,
                texels,
            }
            .to_rgba8(ColorSpace::Srgb);
        }
        let Some(variant) = self.encoding.variant() else {
            return ImageData {
                width,
                height,
                rgba8: data.clone(),
            };
        };
        let (padded_width, padded_height) = (width.next_multiple_of(4), height.next_multiple_of(4));
        let mut padded = vec![0; padded_width as usize * padded_height as usize * 4];
        block_compression::decode::decompress_blocks_as_rgba8(
            variant,
            padded_width,
            padded_height,
            data,
            &mut padded,
        );
        let mut rgba8 = Vec::with_capacity(width as usize * height as usize * 4);
        for row in padded
            .chunks_exact(padded_width as usize * 4)
            .take(height as usize)
        {
            rgba8.extend_from_slice(&row[..width as usize * 4]);
        }
        if self.encoding == TextureEncoding::Bc5 {
            for texel in rgba8.as_chunks_mut::<4>().0 {
                texel[2] = 255;
                texel[3] = 255;
            }
        }
        ImageData {
            width,
            height,
            rgba8,
        }
    }

    /// A level as RGBA half floats (little-endian, 8 bytes a texel), for a GPU that has no
    /// BC6H. The eight-bit encodings give their values scaled to 0 to 1, as stored.
    pub fn decode_level_rgba16f(&self, level: usize) -> Vec<u8> {
        let (width, height) = self.level_size(level);
        let halves: Vec<f16> = match self.encoding {
            TextureEncoding::Rgba16f => return self.levels[level].clone(),
            // Block by block: the crate's whole-image RGBA16F decoder writes three channels a
            // texel into rows it steps through four at a time, which scrambles every texel
            // after the first of a row. Its block decoder is right, and gives RGB.
            TextureEncoding::Bc6h => {
                let blocks_wide = width.div_ceil(4) as usize;
                let mut rgba = vec![f16::ONE; width as usize * height as usize * 4];
                for (index, block) in self.levels[level].as_chunks::<16>().0.iter().enumerate() {
                    let mut rgb = [f16::ZERO; 48];
                    block_compression::decode::decode_block_bc6h(block, &mut rgb, 12, false);
                    let (bx, by) = (index % blocks_wide * 4, index / blocks_wide * 4);
                    for (y, row) in rgb.as_chunks::<12>().0.iter().enumerate() {
                        for (x, texel) in row.as_chunks::<3>().0.iter().enumerate() {
                            let (x, y) = (bx + x, by + y);
                            if x < width as usize && y < height as usize {
                                let at = (y * width as usize + x) * 4;
                                rgba[at..at + 3].copy_from_slice(texel);
                            }
                        }
                    }
                }
                rgba
            }
            _ => self
                .decode_level(level)
                .rgba8
                .iter()
                .map(|&v| f16::from_f32(f32::from(v) / 255.0))
                .collect(),
        };
        halves
            .iter()
            .flat_map(|h| h.to_bits().to_le_bytes())
            .collect()
    }

    /// A floating-point level's texels as f32.
    fn decode_level_f32(&self, level: usize) -> Vec<[f32; 4]> {
        self.decode_level_rgba16f(level)
            .as_chunks::<8>()
            .0
            .iter()
            .map(|texel| {
                std::array::from_fn(|c| {
                    f16::from_bits(u16::from_le_bytes([texel[2 * c], texel[2 * c + 1]])).to_f32()
                })
            })
            .collect()
    }

    /// Checks that the levels are complete and sized for the encoding.
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err("texture has no texels".into());
        }
        if self.encoding.is_block_compressed()
            && (!self.width.is_multiple_of(4) || !self.height.is_multiple_of(4))
        {
            return Err("block-compressed texture size is not a multiple of 4".into());
        }
        let expected = crate::mip_level_count(self.width, self.height) as usize;
        if self.levels.len() != expected {
            return Err(format!(
                "texture has {} mip levels, expected {expected}",
                self.levels.len()
            ));
        }
        for (i, level) in self.levels.iter().enumerate() {
            let (width, height) = self.level_size(i);
            if level.len() != self.encoding.level_bytes(width, height) {
                return Err(format!("mip level {i} has the wrong size"));
            }
        }
        Ok(())
    }
}

/// Encodes one level, padding it to whole blocks by repeating the last row and column.
fn encode_level(level: &ImageData, encoding: TextureEncoding) -> Vec<u8> {
    let Some(variant) = encoding.variant() else {
        return level.rgba8.clone();
    };
    let (width, height) = (
        level.width.next_multiple_of(4),
        level.height.next_multiple_of(4),
    );
    let mut padded = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let texel = level.pixel(x.min(level.width - 1), y.min(level.height - 1));
            padded.extend_from_slice(&texel);
        }
    }
    let mut blocks = vec![0; variant.blocks_byte_size(width, height)];
    block_compression::encode::compress_rgba8(
        variant,
        &padded,
        &mut blocks,
        width,
        height,
        width * 4,
    );
    blocks
}

/// Encodes one floating-point level as half floats or BC6H, padding BC6H to whole blocks by
/// repeating the last row and column.
fn encode_float_level(level: &FloatLevel, encoding: TextureEncoding) -> Vec<u8> {
    let halves = level.to_rgba16f();
    let Some(variant) = encoding.variant() else {
        return halves
            .iter()
            .flat_map(|h| h.to_bits().to_le_bytes())
            .collect();
    };
    let (width, height) = (
        level.width.next_multiple_of(4),
        level.height.next_multiple_of(4),
    );
    let mut padded = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        let row = y.min(level.height - 1) as usize * level.width as usize;
        for x in 0..width {
            let texel = row + x.min(level.width - 1) as usize;
            padded.extend_from_slice(&halves[texel * 4..texel * 4 + 4]);
        }
    }
    let mut blocks = vec![0; variant.blocks_byte_size(width, height)];
    block_compression::encode::compress_rgba16(
        variant,
        &padded,
        &mut blocks,
        width,
        height,
        width * 4,
    );
    blocks
}

/// How many top levels a `width` × `height` chain loses to fit `max_size` on both sides.
fn levels_over(width: u32, height: u32, max_size: Option<u32>) -> usize {
    let Some(max_size) = max_size else {
        return 0;
    };
    let mut skip = 0;
    loop {
        let (w, h) = mip_size(width, height, skip);
        if w.max(h) <= max_size.max(1) {
            return skip;
        }
        skip += 1;
    }
}

/// The size of mip level `level` of a `width` × `height` texture.
fn mip_size(width: u32, height: u32, level: usize) -> (u32, u32) {
    ((width >> level).max(1), (height >> level).max(1))
}

/// The encoding a source gets: what its settings ask for, or what its use implies, BC6H for
/// an opaque high dynamic range picture among them. Block compression needs a size in whole
/// blocks and `compress` on; without either a texture is stored uncompressed, in half floats
/// if it was going to be floating point.
fn choose_encoding(
    source: &SourceImage,
    usage: TextureUsage,
    processing: &TextureProcessing,
    (width, height): (u32, u32),
    compress: bool,
) -> TextureEncoding {
    let blocks = compress && width.is_multiple_of(4) && height.is_multiple_of(4);
    let or_plain = |encoding: TextureEncoding| match (blocks, encoding.is_float()) {
        (true, _) => encoding,
        (false, true) => TextureEncoding::Rgba16f,
        (false, false) => TextureEncoding::Rgba8,
    };
    match processing.compression {
        TextureCompression::Auto => {
            let picture = usage.color && !usage.normal && !usage.data && !usage.sprite;
            if source.is_float() && picture && source.is_opaque() {
                or_plain(TextureEncoding::Bc6h)
            } else {
                usage.encoding(width, height, compress)
            }
        }
        TextureCompression::Bc7 => or_plain(TextureEncoding::Bc7),
        TextureCompression::Bc5 => or_plain(TextureEncoding::Bc5),
        TextureCompression::Bc6h => or_plain(TextureEncoding::Bc6h),
        TextureCompression::Uncompressed if source.is_float() => TextureEncoding::Rgba16f,
        TextureCompression::Uncompressed => TextureEncoding::Rgba8,
    }
}

/// A texture as loaded: a decoded image, or a cooked texture from a pack.
#[derive(Debug, Clone, PartialEq)]
pub enum TextureData {
    Image(ImageData),
    Cooked(CookedTexture),
}

impl TextureData {
    pub fn width(&self) -> u32 {
        match self {
            Self::Image(image) => image.width,
            Self::Cooked(texture) => texture.width,
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            Self::Image(image) => image.height,
            Self::Cooked(texture) => texture.height,
        }
    }

    /// The full-size image (decoded from a cooked texture's first level).
    pub fn image(&self) -> Cow<'_, ImageData> {
        match self {
            Self::Image(image) => Cow::Borrowed(image),
            Self::Cooked(texture) => Cow::Owned(texture.decode_level(0)),
        }
    }
}

impl From<ImageData> for TextureData {
    fn from(image: ImageData) -> Self {
        Self::Image(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth gradient with some noise, `width` × `height`.
    pub(crate) fn gradient(width: u32, height: u32) -> ImageData {
        let mut rgba8 = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let noise = ((x * 7 + y * 13) % 5) as u8;
                rgba8.extend_from_slice(&[
                    ((x * 255 / width.max(2)) as u8).saturating_add(noise),
                    (y * 255 / height.max(2)) as u8,
                    128 + noise,
                    255,
                ]);
            }
        }
        ImageData {
            width,
            height,
            rgba8,
        }
    }

    fn max_error(a: &ImageData, b: &ImageData, channels: usize) -> u8 {
        a.rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(b.rgba8.as_chunks::<4>().0)
            .flat_map(|(a, b)| (0..channels).map(move |c| a[c].abs_diff(b[c])))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn encodings_follow_usage_and_size() {
        let color = TextureUsage {
            color: true,
            ..Default::default()
        };
        let normal = TextureUsage {
            normal: true,
            ..Default::default()
        };
        assert_eq!(color.encoding(64, 32, true), TextureEncoding::Bc7);
        assert_eq!(normal.encoding(64, 32, true), TextureEncoding::Bc5);
        assert_eq!(color.encoding(64, 30, true), TextureEncoding::Rgba8);
        assert_eq!(color.encoding(64, 32, false), TextureEncoding::Rgba8);
        assert_eq!(
            normal.merge(color).encoding(64, 32, true),
            TextureEncoding::Rgba8
        );
        let sprite = TextureUsage {
            sprite: true,
            ..color
        };
        assert_eq!(sprite.encoding(64, 32, true), TextureEncoding::Rgba8);
        assert_eq!(normal.merge(color).color_space(), ColorSpace::Linear);
        assert_eq!(color.color_space(), ColorSpace::Srgb);
    }

    #[test]
    fn block_compression_stays_close_and_covers_every_level() {
        let image = gradient(64, 32);
        let color = TextureUsage {
            color: true,
            ..Default::default()
        };
        let bc7 = CookedTexture::cook(&image, color, true);
        assert_eq!(bc7.encoding, TextureEncoding::Bc7);
        bc7.validate().unwrap();
        assert_eq!(bc7.levels.len(), 7);
        assert_eq!(bc7.levels[0].len(), 16 * 8 * 16, "one byte per texel");
        assert_eq!(bc7.level_size(6), (1, 1));
        let chain = image.mip_chain(ColorSpace::Srgb);
        for (i, level) in chain.iter().enumerate() {
            let decoded = bc7.decode_level(i);
            assert_eq!((decoded.width, decoded.height), (level.width, level.height));
            assert!(max_error(&decoded, level, 4) <= 12, "level {i}");
        }

        let normal = TextureUsage {
            normal: true,
            ..Default::default()
        };
        let bc5 = CookedTexture::cook(&image, normal, true);
        assert_eq!(bc5.encoding, TextureEncoding::Bc5);
        let decoded = bc5.decode_level(0);
        assert!(max_error(&decoded, &image, 2) <= 8);
        assert_eq!(decoded.pixel(3, 3)[2..], [255, 255]);

        let exact = CookedTexture::cook(&image, color, false);
        assert_eq!(exact.encoding, TextureEncoding::Rgba8);
        for (i, level) in chain.iter().enumerate() {
            assert_eq!(&exact.decode_level(i), level);
        }
    }

    #[test]
    fn cooking_is_deterministic() {
        let image = gradient(16, 16);
        let usage = TextureUsage {
            data: true,
            ..Default::default()
        };
        assert_eq!(
            CookedTexture::cook(&image, usage, true),
            CookedTexture::cook(&image, usage, true)
        );
    }
}
