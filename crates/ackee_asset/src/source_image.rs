//! Source images at the precision they were stored in.
//!
//! [`ImageData`] is eight bits a channel, which is what a GPU samples and what the block
//! encoders take. A 16-bit PNG or TIFF, or a floating-point EXR, holds more than that, and
//! truncating it before the mip chain is built throws the extra bits away exactly where they
//! matter: every smaller level would be the average of already-rounded values. A
//! [`SourceImage`] keeps what the file had, so the chain is built in floating point and each
//! level is rounded once, on its way to the encoder.
//!
//! Eight-bit sources never take that path. Their chains are built as they always were, with
//! the integer filter in [`ImageData::downsample`], so an existing texture cooks to the same
//! bytes it always did.

use std::path::Path;
use std::sync::OnceLock;

use block_compression::half::f16;

use crate::AssetError;
use crate::mesh::ImageData;
use crate::texture::{ChannelSource, ColorSpace, MipFilter, linear_to_srgb_value, srgb_to_linear};

/// The texels of a [`SourceImage`], RGBA, row by row.
#[derive(Clone, PartialEq)]
pub enum SourceTexels {
    /// Eight bits a channel: PNG, JPEG, TGA, WebP, DDS and most TIFFs.
    Rgba8(Vec<u8>),
    /// Sixteen bits a channel: 16-bit PNG and TIFF.
    Rgba16(Vec<u16>),
    /// Floating point, linear light: EXR, and floating-point TIFF.
    Rgba32F(Vec<f32>),
}

/// A decoded image, at the precision its file stored.
#[derive(Clone, PartialEq)]
pub struct SourceImage {
    pub width: u32,
    pub height: u32,
    pub texels: SourceTexels,
}

impl std::fmt::Debug for SourceTexels {
    /// The precision and the count, not millions of values.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rgba8(t) => write!(f, "Rgba8({} values)", t.len()),
            Self::Rgba16(t) => write!(f, "Rgba16({} values)", t.len()),
            Self::Rgba32F(t) => write!(f, "Rgba32F({} values)", t.len()),
        }
    }
}

impl std::fmt::Debug for SourceImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceImage")
            .field("size", &(self.width, self.height))
            .field("texels", &self.texels)
            .finish()
    }
}

impl From<ImageData> for SourceImage {
    fn from(image: ImageData) -> Self {
        Self {
            width: image.width,
            height: image.height,
            texels: SourceTexels::Rgba8(image.rgba8),
        }
    }
}

impl SourceImage {
    /// Decodes any of the [`crate::TEXTURE_EXTENSIONS`]; `path` names the file in errors, and
    /// its extension says what the bytes are when they do not (a TGA has no signature).
    pub fn decode(path: &Path, bytes: &[u8]) -> Result<Self, AssetError> {
        let unsupported = |reason: String| AssetError::Unsupported {
            path: path.to_owned(),
            reason,
        };
        // The signature first, which is all `image::load_from_memory` ever looked at, so a
        // PNG or a JPEG decodes exactly as it did; the extension only for what has none.
        let format = image::guess_format(bytes)
            .or_else(|_| image::ImageFormat::from_path(path))
            .map_err(|e| unsupported(e.to_string()))?;
        let image = image::load_from_memory_with_format(bytes, format)
            .map_err(|e| unsupported(e.to_string()))?;
        let (width, height) = (image.width(), image.height());
        use image::DynamicImage as D;
        let texels = match &image {
            D::ImageRgb32F(_) | D::ImageRgba32F(_) => {
                SourceTexels::Rgba32F(image.to_rgba32f().into_raw())
            }
            D::ImageLuma16(_) | D::ImageLumaA16(_) | D::ImageRgb16(_) | D::ImageRgba16(_) => {
                SourceTexels::Rgba16(image.to_rgba16().into_raw())
            }
            _ => SourceTexels::Rgba8(image.to_rgba8().into_raw()),
        };
        Ok(Self {
            width,
            height,
            texels,
        })
    }

    /// Whether the texels are floating point, linear light and possibly above one: a high
    /// dynamic range picture.
    pub fn is_float(&self) -> bool {
        matches!(self.texels, SourceTexels::Rgba32F(_))
    }

    /// Whether the texels have more than eight bits a channel.
    pub fn is_high_precision(&self) -> bool {
        !matches!(self.texels, SourceTexels::Rgba8(_))
    }

    /// Whether every texel's alpha is one.
    pub fn is_opaque(&self) -> bool {
        match &self.texels {
            SourceTexels::Rgba8(t) => t.iter().skip(3).step_by(4).all(|&a| a == u8::MAX),
            SourceTexels::Rgba16(t) => t.iter().skip(3).step_by(4).all(|&a| a == u16::MAX),
            SourceTexels::Rgba32F(t) => t.iter().skip(3).step_by(4).all(|&a| a >= 1.0),
        }
    }

    /// The image as eight-bit RGBA whose bytes mean what `space` says: an eight-bit source as
    /// it is, a 16-bit one rounded, and a floating-point one (linear light) encoded as sRGB
    /// for colour or clamped to 0 to 1 for data.
    pub fn to_rgba8(&self, space: ColorSpace) -> ImageData {
        let rgba8 = match &self.texels {
            SourceTexels::Rgba8(texels) => texels.clone(),
            SourceTexels::Rgba16(texels) => texels.iter().map(|&v| u16_to_u8(v)).collect(),
            SourceTexels::Rgba32F(texels) => texels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&texel| quantize_texel(texel, space))
                .collect(),
        };
        ImageData {
            width: self.width,
            height: self.height,
            rgba8,
        }
    }

    /// [`SourceImage::to_rgba8`], without copying an eight-bit image.
    pub fn into_rgba8(self, space: ColorSpace) -> ImageData {
        match self.texels {
            SourceTexels::Rgba8(rgba8) => ImageData {
                width: self.width,
                height: self.height,
                rgba8,
            },
            _ => self.to_rgba8(space),
        }
    }

    /// The image with its channels rearranged and, for a DirectX normal map, green turned
    /// the other way up. Done on the stored values at their own precision, before anything
    /// is decoded from sRGB.
    pub fn remap(&self, channels: Option<[ChannelSource; 4]>, flip_green: bool) -> SourceImage {
        let mut mapping = channels.unwrap_or(ChannelSource::IDENTITY);
        if flip_green {
            mapping[1] = match mapping[1] {
                ChannelSource::Red => ChannelSource::InvertedRed,
                ChannelSource::Green => ChannelSource::InvertedGreen,
                ChannelSource::Blue => ChannelSource::InvertedBlue,
                ChannelSource::Alpha => ChannelSource::InvertedAlpha,
                ChannelSource::InvertedRed => ChannelSource::Red,
                ChannelSource::InvertedGreen => ChannelSource::Green,
                ChannelSource::InvertedBlue => ChannelSource::Blue,
                ChannelSource::InvertedAlpha => ChannelSource::Alpha,
                ChannelSource::Zero => ChannelSource::One,
                ChannelSource::One => ChannelSource::Zero,
            };
        }
        if mapping == ChannelSource::IDENTITY {
            return self.clone();
        }
        fn apply<T: Copy + Default + std::ops::Sub<Output = T>>(
            texels: &[T],
            mapping: [ChannelSource; 4],
            max: T,
        ) -> Vec<T> {
            let mut out = Vec::with_capacity(texels.len());
            for texel in texels.as_chunks::<4>().0 {
                out.extend(mapping.map(|source| source.pick(*texel, max)));
            }
            out
        }
        let texels = match &self.texels {
            SourceTexels::Rgba8(t) => SourceTexels::Rgba8(apply(t, mapping, u8::MAX)),
            SourceTexels::Rgba16(t) => SourceTexels::Rgba16(apply(t, mapping, u16::MAX)),
            SourceTexels::Rgba32F(t) => SourceTexels::Rgba32F(apply(t, mapping, 1.0)),
        };
        SourceImage {
            width: self.width,
            height: self.height,
            texels,
        }
    }

    /// The first level of a floating-point mip chain: colour in linear light, data as stored
    /// but scaled to 0 to 1.
    pub(crate) fn float_level(&self, space: ColorSpace) -> FloatLevel {
        let texels = match &self.texels {
            SourceTexels::Rgba8(t) => {
                let table = srgb8_to_linear_f32();
                t.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|texel| {
                        std::array::from_fn(|c| match space == ColorSpace::Srgb && c < 3 {
                            true => table[usize::from(texel[c])],
                            false => f32::from(texel[c]) / 255.0,
                        })
                    })
                    .collect()
            }
            SourceTexels::Rgba16(t) => {
                let table = (space == ColorSpace::Srgb).then(srgb16_to_linear_f32);
                t.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|texel| {
                        std::array::from_fn(|c| match (table, c < 3) {
                            (Some(table), true) => table[usize::from(texel[c])],
                            _ => f32::from(texel[c]) / 65535.0,
                        })
                    })
                    .collect()
            }
            // Already linear light, whatever it is a picture of.
            SourceTexels::Rgba32F(t) => t.as_chunks::<4>().0.to_vec(),
        };
        FloatLevel {
            width: self.width,
            height: self.height,
            texels,
        }
    }
}

/// One level of a floating-point mip chain: colour in linear light, data as stored.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FloatLevel {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<[f32; 4]>,
}

impl FloatLevel {
    fn texel(&self, x: u32, y: u32) -> [f32; 4] {
        self.texels[(y * self.width + x) as usize]
    }

    /// The next smaller level, the same shape [`ImageData::downsample`] gives: half the size
    /// rounded down, an odd last row or column only counting towards the texels beside it.
    pub fn downsample(&self, filter: MipFilter) -> FloatLevel {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut texels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            let rows = [2 * y, (2 * y + 1).min(self.height - 1)];
            for x in 0..width {
                let columns = [2 * x, (2 * x + 1).min(self.width - 1)];
                texels.push(match filter {
                    MipFilter::Nearest => {
                        self.texel(columns[0].min(self.width - 1), rows[0].min(self.height - 1))
                    }
                    MipFilter::Box | MipFilter::Kaiser => {
                        let mut sum = [0.0f32; 4];
                        for row in rows {
                            for column in columns {
                                let texel = self.texel(column, row);
                                for c in 0..4 {
                                    sum[c] += texel[c];
                                }
                            }
                        }
                        sum.map(|s| s * 0.25)
                    }
                });
            }
        }
        FloatLevel {
            width,
            height,
            texels,
        }
    }

    /// This level followed by every smaller one, down to 1×1.
    pub fn chain(self, filter: MipFilter) -> Vec<FloatLevel> {
        let mut levels = vec![self];
        while let Some(last) = levels.last()
            && (last.width > 1 || last.height > 1)
        {
            let next = last.downsample(filter);
            levels.push(next);
        }
        levels
    }

    /// Rounded to eight bits a channel, colour encoded as sRGB.
    pub fn to_rgba8(&self, space: ColorSpace) -> ImageData {
        ImageData {
            width: self.width,
            height: self.height,
            rgba8: self
                .texels
                .iter()
                .flat_map(|&texel| quantize_texel(texel, space))
                .collect(),
        }
    }

    /// As half floats, colour in linear light. Negative colour is clamped to zero, which is
    /// all BC6H's unsigned form can hold, and colour past the largest half float (65,504) to
    /// that, rather than becoming infinity, which neither BC6H nor a sampler can use; alpha
    /// is clamped to 0 to 1.
    pub fn to_rgba16f(&self) -> Vec<f16> {
        self.texels
            .iter()
            .flat_map(|texel| {
                let colour = |v: f32| {
                    f16::from_f32(if v.is_nan() {
                        0.0
                    } else {
                        v.clamp(0.0, f16::MAX.to_f32())
                    })
                };
                [
                    colour(texel[0]),
                    colour(texel[1]),
                    colour(texel[2]),
                    f16::from_f32(if texel[3].is_nan() {
                        1.0
                    } else {
                        texel[3].clamp(0.0, 1.0)
                    }),
                ]
            })
            .collect()
    }
}

/// A floating-point texel (colour in linear light) to eight bits.
fn quantize_texel(texel: [f32; 4], space: ColorSpace) -> [u8; 4] {
    std::array::from_fn(|c| {
        let value = f64::from(texel[c]);
        let value = if value.is_nan() { 0.0 } else { value };
        let encoded = match space == ColorSpace::Srgb && c < 3 {
            true => linear_to_srgb_value(value),
            false => value.clamp(0.0, 1.0),
        };
        (encoded * 255.0).round() as u8
    })
}

/// 16 bits to 8, correctly rounded, which is what the `image` crate's own conversion does.
fn u16_to_u8(value: u16) -> u8 {
    ((2 * u32::from(value) + 257) / 514) as u8
}

fn srgb8_to_linear_f32() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|v| srgb_to_linear(v as f64 / 255.0) as f32))
}

fn srgb16_to_linear_f32() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=u16::MAX)
            .map(|v| srgb_to_linear(f64::from(v) / 65535.0) as f32)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_bits_round_like_the_image_crate() {
        for value in [0u16, 1, 128, 129, 255, 256, 257, 32767, 32768, 65278, 65535] {
            let ours = u16_to_u8(value);
            let theirs = image::DynamicImage::ImageLuma16(image::ImageBuffer::from_pixel(
                1,
                1,
                image::Luma([value]),
            ))
            .to_luma8()
            .into_raw()[0];
            assert_eq!(ours, theirs, "{value}");
        }
    }

    #[test]
    fn remapping_moves_and_inverts_channels() {
        let image = SourceImage::from(ImageData {
            width: 1,
            height: 1,
            rgba8: vec![10, 20, 30, 40],
        });
        let flipped = image.remap(None, true);
        assert_eq!(
            flipped.to_rgba8(ColorSpace::Linear).rgba8,
            [10, 235, 30, 40]
        );
        let unity_mask = [
            ChannelSource::Green,
            ChannelSource::InvertedAlpha,
            ChannelSource::Red,
            ChannelSource::One,
        ];
        let orm = image.remap(Some(unity_mask), false);
        assert_eq!(orm.to_rgba8(ColorSpace::Linear).rgba8, [20, 215, 10, 255]);
        assert_eq!(image.remap(None, false), image);
    }

    #[test]
    fn float_texels_encode_as_srgb_for_colour_and_clamp_for_data() {
        let image = SourceImage {
            width: 2,
            height: 1,
            texels: SourceTexels::Rgba32F(vec![0.25, 0.6, 4.0, 1.0, -1.0, 0.0, 1.0, 0.6]),
        };
        assert_eq!(
            image.to_rgba8(ColorSpace::Srgb).rgba8,
            [137, 203, 255, 255, 0, 0, 255, 153]
        );
        assert_eq!(
            image.to_rgba8(ColorSpace::Linear).rgba8,
            [64, 153, 255, 255, 0, 0, 255, 153]
        );
        assert!(image.is_float() && !image.is_opaque());
    }
}
