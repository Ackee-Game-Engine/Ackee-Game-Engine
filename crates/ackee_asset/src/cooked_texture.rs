//! Cooked textures: a full mip chain, block-compressed where that's possible.
//!
//! `ackee cook` stores material textures in this form. Color and data maps become BC7,
//! normal maps BC5 (X and Y only; shaders rebuild Z), high dynamic range pictures BC6H, and
//! anything else, or anything whose size isn't a multiple of 4, stays RGBA8 (or half floats)
//! with its mip chain. A texture whose settings ask for the smallest format (Phase 75a) can be
//! BC4 (one channel, read as red) or BC1 (opaque colour), half the size of BC7. GPUs without BC support get the levels decoded on the CPU
//! ([`CookedTexture::decode_level`] and [`CookedTexture::decode_level_rgba16f`]).

use std::borrow::Cow;

use block_compression::half::f16;
use block_compression::{BC6HSettings, BC7Settings, CompressionVariant};

use ackee_gpu_jobs::{Equivalence, GpuJobs, Ran, Task, ToolDevice};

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
    /// BC1: opaque RGB, half a byte per texel (Phase 75a).
    Bc1,
    /// BC4: one channel, red, half a byte per texel (Phase 75a). Sampled as (r, 0, 0, 1).
    Bc4,
    /// ASTC in 4×4 blocks, 1 byte per texel: what BC7 and BC5 become for phones and tablets
    /// (Phase 100A11).
    Astc4x4,
    /// ASTC in 8×8 blocks, a quarter of a byte per texel: what BC1 and BC4 become for phones
    /// and tablets, where the texture keeps [`BC1_MIN_PSNR`] in it.
    Astc8x8,
}

impl TextureEncoding {
    /// Every encoding, for a cache to store one by its place here; new ones go at the end.
    pub const ALL: [Self; 9] = [
        Self::Rgba8,
        Self::Bc7,
        Self::Bc5,
        Self::Bc6h,
        Self::Rgba16f,
        Self::Bc1,
        Self::Bc4,
        Self::Astc4x4,
        Self::Astc8x8,
    ];
}

/// What the cook compresses material textures into: nothing, the desktop's BC formats, or the
/// ASTC of phones and tablets (Phase 100A11). `true` and `false` are BC and nothing, as the
/// cook's `compress` flag always was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextureTarget {
    Uncompressed,
    #[default]
    Bc,
    Astc,
}

impl From<bool> for TextureTarget {
    fn from(compress: bool) -> Self {
        if compress {
            Self::Bc
        } else {
            Self::Uncompressed
        }
    }
}

impl TextureTarget {
    pub fn compresses(self) -> bool {
        self != Self::Uncompressed
    }

    /// The encoding a texture planned in BC gets on this target, at the size it starts at.
    /// ASTC has no high dynamic range form in the LDR profile phones all have, so BC6H's
    /// pictures stay half floats there; 8×8 blocks need a size in whole 8×8 blocks.
    pub fn apply(self, encoding: TextureEncoding, width: u32, height: u32) -> TextureEncoding {
        if self != Self::Astc {
            return encoding;
        }
        let eights = width.is_multiple_of(8) && height.is_multiple_of(8);
        match encoding {
            TextureEncoding::Bc7 | TextureEncoding::Bc5 => TextureEncoding::Astc4x4,
            TextureEncoding::Bc1 | TextureEncoding::Bc4 if eights => TextureEncoding::Astc8x8,
            TextureEncoding::Bc1 | TextureEncoding::Bc4 => TextureEncoding::Astc4x4,
            TextureEncoding::Bc6h => TextureEncoding::Rgba16f,
            other => other,
        }
    }
}

impl TextureEncoding {
    fn variant(self) -> Option<CompressionVariant> {
        match self {
            Self::Rgba8 | Self::Rgba16f => None,
            Self::Bc7 => Some(CompressionVariant::BC7(BC7Settings::alpha_basic())),
            Self::Bc5 => Some(CompressionVariant::BC5),
            Self::Bc6h => Some(CompressionVariant::BC6H(BC6HSettings::basic())),
            Self::Bc1 => Some(CompressionVariant::BC1),
            Self::Bc4 => Some(CompressionVariant::BC4),
            Self::Astc4x4 | Self::Astc8x8 => None,
        }
    }

    /// [`Self::variant`] for a level's own texels: BC7 looks for no alpha in one that has none,
    /// the same colour a quarter sooner. (Either way BC7 may store an opaque texel's alpha one
    /// step short of full.)
    fn variant_for(self, rgba8: &[u8]) -> Option<CompressionVariant> {
        match self {
            Self::Bc7 if rgba8.as_chunks::<4>().0.iter().all(|t| t[3] == 255) => {
                Some(CompressionVariant::BC7(BC7Settings::opaque_basic()))
            }
            _ => self.variant(),
        }
    }

    /// The ASTC block size, for the ASTC encodings.
    pub fn astc_block(self) -> Option<crate::astc::AstcBlock> {
        match self {
            Self::Astc4x4 => Some(crate::astc::AstcBlock::B4X4),
            Self::Astc8x8 => Some(crate::astc::AstcBlock::B8X8),
            _ => None,
        }
    }

    /// The side of a block in texels: 1 for the uncompressed encodings. A block-compressed
    /// texture's size must be whole blocks.
    pub fn block_size(self) -> u32 {
        match (self.astc_block(), self.variant()) {
            (Some(block), _) => block.width,
            (None, Some(_)) => 4,
            (None, None) => 1,
        }
    }

    /// Whether a `width` × `height` level is whole blocks of this encoding.
    pub fn whole_blocks(self, width: u32, height: u32) -> bool {
        let side = self.block_size();
        width.is_multiple_of(side) && height.is_multiple_of(side)
    }

    /// The name settings files, reports and the texture viewer use.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rgba8 => "RGBA8",
            Self::Bc7 => "BC7",
            Self::Bc5 => "BC5",
            Self::Bc6h => "BC6H",
            Self::Rgba16f => "RGBA16F",
            Self::Bc1 => "BC1",
            Self::Bc4 => "BC4",
            Self::Astc4x4 => "ASTC 4x4",
            Self::Astc8x8 => "ASTC 8x8",
        }
    }

    /// Whether the levels are stored in 4×4 blocks.
    pub fn is_block_compressed(self) -> bool {
        self.variant().is_some() || self.astc_block().is_some()
    }

    /// Whether the texels are floating point: linear light that may go above one.
    pub fn is_float(self) -> bool {
        matches!(self, Self::Bc6h | Self::Rgba16f)
    }

    /// The stored size of a `width` × `height` level. Block-compressed levels cover whole
    /// 4×4 blocks.
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        if let Some(block) = self.astc_block() {
            return block.level_bytes(width, height);
        }
        match self.variant() {
            None if self == Self::Rgba16f => width as usize * height as usize * 8,
            None => width as usize * height as usize * 4,
            Some(variant) => variant.blocks_byte_size(width, height),
        }
    }
}

/// What a texture is used for, gathered from every material (and sprite) that uses it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TextureUsage {
    /// A base color or emissive map (sRGB).
    pub color: bool,
    /// A normal map.
    pub normal: bool,
    /// A metallic-roughness map, or anything else read as linear data in more than one
    /// channel.
    pub data: bool,
    /// A sprite, particle or UI image, which loads its first level only.
    pub sprite: bool,
    /// An occlusion or height map: linear data a slot reads from red alone (Phase 75a). It
    /// cooks as `data` does unless its settings ask for the smallest format, which for a
    /// texture used only this way is BC4.
    pub mask: bool,
}

impl TextureUsage {
    pub fn merge(self, other: Self) -> Self {
        Self {
            color: self.color || other.color,
            normal: self.normal || other.normal,
            data: self.data || other.data,
            sprite: self.sprite || other.sprite,
            mask: self.mask || other.mask,
        }
    }

    /// Whether a material samples the texture (and so it's worth cooking).
    pub fn is_material(self) -> bool {
        self.color || self.normal || self.data || self.mask
    }

    /// Whether every use reads the red channel alone, so BC4 holds all of it.
    pub fn is_red_only(self) -> bool {
        self.mask && !self.color && !self.normal && !self.data && !self.sprite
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
        let other = self.color || self.data || self.mask;
        if !compress || !blocks || self.sprite || (self.normal && other) {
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
    pub fn cook(image: &ImageData, usage: TextureUsage, target: impl Into<TextureTarget>) -> Self {
        let target = target.into();
        let encoding = target.apply(
            usage.encoding(image.width, image.height, target.compresses()),
            image.width,
            image.height,
        );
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
        target: impl Into<TextureTarget>,
    ) -> Self {
        let source = remapped(source, processing);
        let source = source.as_ref();
        let (skip, (width, height), planned, space) =
            Self::plan(source, usage, processing, target.into());
        let options = mip_options(usage, processing, planned.encoding);
        let mut encoding = planned.encoding;
        let levels = if !source.is_high_precision() && !encoding.is_float() {
            let chain = source.to_rgba8(space).mip_chain_options(space, &options);
            encoding = planned.settle(&chain[skip]);
            chain
                .iter()
                .skip(skip)
                .map(|level| encode_level(level, encoding))
                .collect()
        } else {
            let chain = float_chain(source.float_level(space), &options);
            if planned.fallback.is_some() {
                encoding = planned.settle(&chain[skip].to_rgba8(space));
            }
            chain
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

    /// Floating-point texels in linear light (a face of a sky's backdrop, Phase 50a): their
    /// box-filtered mip chain down to 1×1, as BC6H when `compress` asks and the size is whole
    /// blocks, or half floats. Negative values are clamped to zero, which is all BC6H's
    /// unsigned form holds; alpha is one.
    pub fn cook_float(
        width: u32,
        height: u32,
        texels: Vec<[f32; 4]>,
        target: impl Into<TextureTarget>,
    ) -> Self {
        let encoding = float_encoding(target.into(), width, height);
        let top = FloatLevel {
            width,
            height,
            texels,
        };
        let levels = top
            .chain(crate::texture::MipFilter::Box)
            .iter()
            .map(|level| encode_float_level_banded(level, encoding))
            .collect();
        Self {
            width,
            height,
            encoding,
            levels,
        }
    }

    /// [`Self::cook_float`] with its BC6H blocks from `block_compression`'s GPU encoder
    /// (Phase 57c), held to the CPU's within [`GPU_BLOCK_PSNR`]. Where the encoder does not
    /// build (Direct3D 12 with FXC) the blocks are the CPU's. Half floats are the CPU's bytes.
    pub fn cook_float_gpu(
        jobs: &mut GpuJobs,
        width: u32,
        height: u32,
        texels: Vec<[f32; 4]>,
        target: impl Into<TextureTarget>,
    ) -> Result<Self, String> {
        let encoding = float_encoding(target.into(), width, height);
        let top = FloatLevel {
            width,
            height,
            texels,
        };
        let on_gpu = encoding.is_block_compressed() && !jobs.compiles_with_fxc();
        let levels = top
            .chain(crate::texture::MipFilter::Box)
            .iter()
            .map(|level| match on_gpu {
                true => encode_float_level_on(jobs, level, encoding),
                false => Ok(encode_float_level_banded(level, encoding)),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            width,
            height,
            encoding,
            levels,
        })
    }

    /// A level of a floating-point texture as RGB floats, rows from the top (BC6H decoded).
    pub fn decode_level_rgb32f(&self, level: usize) -> Vec<[f32; 3]> {
        self.decode_level_f32(level)
            .into_iter()
            .map(|[r, g, b, _]| [r, g, b])
            .collect()
    }

    /// What [`Self::cook_source`] decides before it encodes anything, for a source with its
    /// channels already rearranged: the levels it drops,
    /// the top level's size, the encoding and the colour space.
    fn plan(
        source: &SourceImage,
        usage: TextureUsage,
        processing: &TextureProcessing,
        target: TextureTarget,
    ) -> (usize, (u32, u32), Planned, ColorSpace) {
        let skip = levels_over(source.width, source.height, processing.max_size);
        let (width, height) = mip_size(source.width, source.height, skip);
        let planned = choose_encoding(
            source,
            usage,
            processing,
            (width, height),
            target.compresses(),
        );
        // BC5 and BC4 have no sRGB form, and two channels (or one) are never a colour: a map
        // sent to either is data.
        let space = match (processing.color_space, planned.encoding) {
            (Some(space), _) => space,
            (None, TextureEncoding::Bc5 | TextureEncoding::Bc4) => ColorSpace::Linear,
            (None, _) => usage.color_space(),
        };
        // Planned in BC, then moved to the target's formats, trial and fallback alike.
        let planned = Planned {
            encoding: target.apply(planned.encoding, width, height),
            fallback: planned
                .fallback
                .map(|fallback| target.apply(fallback, width, height)),
        };
        // ASTC's 8×8 for a red-only map is on trial too: it has no one-channel form as BC4
        // does, so it keeps the texture only where it holds it.
        let planned = match (target, planned.encoding, planned.fallback) {
            (TextureTarget::Astc, TextureEncoding::Astc8x8, None) => Planned {
                encoding: TextureEncoding::Astc8x8,
                fallback: Some(TextureEncoding::Astc4x4),
            },
            _ => planned,
        };
        (skip, (width, height), planned, space)
    }

    /// A texture the GPU has blocks to encode for, ready for it: its levels, padded to whole
    /// blocks. `None` for one it has none for (uncompressed, or ASTC).
    fn prepare_blocks(
        source: &SourceImage,
        usage: TextureUsage,
        processing: &TextureProcessing,
        target: TextureTarget,
    ) -> Option<PreparedBlocks> {
        let source = remapped(source, processing);
        let (skip, (width, height), planned, space) =
            Self::plan(&source, usage, processing, target);
        planned.encoding.variant()?;
        let options = mip_options(usage, processing, planned.encoding);
        let mut encoding = planned.encoding;
        let eight_bit = |level: ImageData| match level.width.is_multiple_of(4)
            && level.height.is_multiple_of(4)
        {
            true => (LevelTexels::Rgba8(level.rgba8), level.width, level.height),
            false => {
                let (padded, width, height) = padded_rgba8(&level);
                (LevelTexels::Rgba8(padded), width, height)
            }
        };
        let levels = if !source.is_high_precision() && !encoding.is_float() {
            let chain = source.to_rgba8(space).mip_chain_options(space, &options);
            encoding = planned.settle(&chain[skip]);
            chain.into_iter().skip(skip).map(eight_bit).collect()
        } else {
            let chain = float_chain(source.float_level(space), &options);
            if planned.fallback.is_some() {
                encoding = planned.settle(&chain[skip].to_rgba8(space));
            }
            chain
                .iter()
                .skip(skip)
                .map(|level| match encoding.is_float() {
                    true => {
                        let (padded, width, height) = padded_rgba16f(level);
                        (LevelTexels::Rgba16f(padded), width, height)
                    }
                    false => eight_bit(level.to_rgba8(space)),
                })
                .collect()
        };
        Some(PreparedBlocks {
            width,
            height,
            encoding,
            levels,
        })
    }

    /// [`Self::cook_source`] on a GPU the caller holds, with no fallback: the GPU half of
    /// [`Self::cook_source_on`].
    pub fn cook_source_gpu(
        jobs: &mut GpuJobs,
        source: &SourceImage,
        usage: TextureUsage,
        processing: &TextureProcessing,
        target: impl Into<TextureTarget>,
    ) -> Result<Self, String> {
        let target = target.into();
        if let Some(prepared) = Self::prepare_blocks(source, usage, processing, target) {
            let pending = prepared.submit(jobs)?;
            return prepared.finish(pending);
        }
        let source = remapped(source, processing);
        let (skip, (width, height), planned, space) =
            Self::plan(&source, usage, processing, target);
        let options = mip_options(usage, processing, planned.encoding);
        let mut encoding = planned.encoding;
        let levels = if !source.is_high_precision() && !encoding.is_float() {
            let top = source.to_rgba8(space);
            // The GPU's mips are the integer box filter's; the rest are the CPU's.
            let chain = match options.filter == crate::texture::MipFilter::Box && options.is_plain()
            {
                true => crate::gpu_tools::mip_chain_with_jobs(jobs, &top, space)?,
                false => top.mip_chain_options(space, &options),
            };
            encoding = planned.settle(&chain[skip]);
            chain
                .iter()
                .skip(skip)
                .map(|level| encode_level_on(jobs, level, encoding))
                .collect::<Result<_, _>>()?
        } else {
            let chain = float_chain(source.float_level(space), &options);
            if planned.fallback.is_some() {
                encoding = planned.settle(&chain[skip].to_rgba8(space));
            }
            chain
                .iter()
                .skip(skip)
                .map(|level| match encoding.is_float() {
                    true => encode_float_level_on(jobs, level, encoding),
                    false => encode_level_on(jobs, &level.to_rgba8(space), encoding),
                })
                .collect::<Result<_, _>>()?
        };
        Ok(Self {
            width,
            height,
            encoding,
            levels,
        })
    }

    /// [`Self::cook_source`] on the device asked for (Phase 57b): the mips of an eight-bit
    /// source and every level's blocks on the GPU, the float chain of a high-precision one on
    /// the CPU. Uncompressed levels are the CPU's bytes; block-compressed ones are
    /// `block_compression`'s GPU encoder, the same algorithm as its CPU one, held to
    /// [`GPU_BLOCK_PSNR`] of the CPU's decoded texels, and so taken only when the GPU is asked
    /// for. With `verify`, the CPU's texture is returned and the GPU's is checked against it.
    pub fn cook_source_on(
        source: &SourceImage,
        usage: TextureUsage,
        processing: &TextureProcessing,
        target: impl Into<TextureTarget>,
        device: ToolDevice,
        verify: bool,
    ) -> Result<(Self, Ran), String> {
        let target = target.into();
        let cpu = || Self::cook_source(source, usage, processing, target);
        if device == ToolDevice::Cpu && !verify {
            return Ok((cpu(), Ran::Cpu { reason: None }));
        }
        // A texture the GPU encodes: everything but its blocks is made here, on this worker,
        // before the device is asked for, and the device is free again while they come back.
        // The mips are the CPU's, which the GPU's are byte for byte.
        if let Some(prepared) = Self::prepare_blocks(source, usage, processing, target) {
            let task = Task {
                name: "texture",
                equivalence: Equivalence::Within(GPU_BLOCK_PSNR),
                compare: &|on_gpu: &Self, reference: &Self| on_gpu.held_to(reference),
            };
            if device == ToolDevice::Auto && !verify {
                return Ok((cpu(), Ran::Cpu { reason: None }));
            }
            return ackee_gpu_jobs::run_in_halves(
                device,
                verify,
                &task,
                |jobs| prepared.submit(jobs),
                |pending| prepared.finish(pending),
                cpu,
            );
        }
        let encoding = Self::plan(&remapped(source, processing), usage, processing, target)
            .2
            .encoding;
        let gpu =
            |jobs: &mut GpuJobs| Self::cook_source_gpu(jobs, source, usage, processing, target);
        let equivalence = match encoding.is_block_compressed() {
            true => Equivalence::Within(GPU_BLOCK_PSNR),
            false => Equivalence::Identical,
        };
        let task = Task {
            name: "texture",
            equivalence,
            compare: &|on_gpu: &Self, reference: &Self| on_gpu.held_to(reference),
        };
        ackee_gpu_jobs::run(device, verify, &task, gpu, cpu)
    }

    /// How close this texture is to `reference`, the same texture cooked on the CPU: the same
    /// bytes, or, block-compressed, every level's decoded texels within [`GPU_BLOCK_PSNR`].
    pub fn held_to(&self, reference: &Self) -> Result<(), String> {
        if (self.width, self.height, self.encoding, self.levels.len())
            != (
                reference.width,
                reference.height,
                reference.encoding,
                reference.levels.len(),
            )
        {
            return Err("a different shape or encoding".to_string());
        }
        if !self.encoding.is_block_compressed() {
            for (level, (a, b)) in self.levels.iter().zip(&reference.levels).enumerate() {
                ackee_gpu_jobs::identical(a, b).map_err(|e| format!("level {level}: {e}"))?;
            }
            return Ok(());
        }
        for level in 0..self.levels.len() {
            let psnr = self.level_psnr(reference, level);
            if psnr < GPU_BLOCK_PSNR {
                return Err(format!(
                    "level {level} is {psnr:.1} dB from the CPU's, under {GPU_BLOCK_PSNR} dB"
                ));
            }
        }
        Ok(())
    }

    /// The peak signal-to-noise ratio of one level against the same level of `reference`, on
    /// decoded texels: infinite when they are the same.
    ///
    /// Eight-bit encodings are measured on their values from 0 to 1. Floating-point ones
    /// (BC6H) are measured over their whole range, not clamped to 0–1: each value `v` as
    /// `log2(1 + v)`, so a sky's shadows and its sun count alike, against the reference
    /// level's brightest such value as the peak (one stop of error at a texel of 1 is
    /// `1 - log2(1.5)`, about 0.42, in this measure).
    pub fn level_psnr(&self, reference: &Self, level: usize) -> f64 {
        let (a, b, peak): (Vec<f64>, Vec<f64>, f64) = match self.encoding.is_float() {
            true => {
                let log = |texels: Vec<[f32; 4]>| -> Vec<f64> {
                    texels
                        .iter()
                        .flat_map(|t| &t[..3])
                        .map(|&v| f64::from(v.max(0.0)).ln_1p() / std::f64::consts::LN_2)
                        .collect()
                };
                let a = log(self.decode_level_f32(level));
                let b = log(reference.decode_level_f32(level));
                let peak = b.iter().copied().fold(0.0f64, f64::max).max(1.0);
                (a, b, peak)
            }
            false => (
                self.decode_level(level)
                    .rgba8
                    .iter()
                    .map(|&v| f64::from(v) / 255.0)
                    .collect(),
                reference
                    .decode_level(level)
                    .rgba8
                    .iter()
                    .map(|&v| f64::from(v) / 255.0)
                    .collect(),
                1.0,
            ),
        };
        let error = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y) * (x - y))
            .sum::<f64>()
            / a.len().max(1) as f64;
        match error {
            0.0 => f64::INFINITY,
            error => 10.0 * (peak * peak / error).log10(),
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
        let whole_blocks = self.encoding.whole_blocks(width, height);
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
        if let Some(block) = self.encoding.astc_block() {
            return ImageData {
                width,
                height,
                rgba8: crate::astc::decode_level(data, width, height, block, false),
            };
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
        // BC4 samples as (r, 0, 0, 1) on a GPU; the crate's decoder leaves alpha at zero.
        if self.encoding == TextureEncoding::Bc4 {
            for texel in rgba8.as_chunks_mut::<4>().0 {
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
        if !self.encoding.whole_blocks(self.width, self.height) {
            return Err(format!(
                "block-compressed texture size is not a multiple of {}",
                self.encoding.block_size()
            ));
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
    if let Some(block) = encoding.astc_block() {
        return encode_astc_level(level, block);
    }
    let Some(variant) = encoding.variant_for(&level.rgba8) else {
        return level.rgba8.clone();
    };
    let (padded, width, height) = padded_rgba8(level);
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

/// An ASTC level, its rows of blocks encoded on the engine's workers. Blocks are encoded
/// alone, so the bytes are the same at any thread count.
fn encode_astc_level(level: &ImageData, block: crate::astc::AstcBlock) -> Vec<u8> {
    // Bands of eight rows of blocks: the last band's partial blocks repeat its edge, which is
    // the level's own edge.
    let row = level.width as usize * 4;
    ackee_core::tasks::par_chunks(&level.rgba8, row * block.height as usize * 8, |_, band| {
        let rows = (band.len() / row) as u32;
        crate::astc::encode_level(band, level.width, rows, block, false)
    })
    .concat()
}

/// A level padded to whole blocks by repeating its last row and column.
fn padded_rgba8(level: &ImageData) -> (Vec<u8>, u32, u32) {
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
    (padded, width, height)
}

/// A floating-point level as half floats padded to whole blocks the same way.
fn padded_rgba16f(level: &FloatLevel) -> (Vec<f16>, u32, u32) {
    let halves = level.to_rgba16f();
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
    (padded, width, height)
}

/// Encodes one floating-point level as half floats or BC6H, padding BC6H to whole blocks by
/// repeating the last row and column.
fn encode_float_level(level: &FloatLevel, encoding: TextureEncoding) -> Vec<u8> {
    let Some(variant) = encoding.variant() else {
        return level
            .to_rgba16f()
            .iter()
            .flat_map(|h| h.to_bits().to_le_bytes())
            .collect();
    };
    let (padded, width, height) = padded_rgba16f(level);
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

/// [`encode_float_level`] with a block-compressed level cut into bands of block rows and the
/// bands encoded on the engine's workers. Blocks are encoded alone, so the bytes are the same
/// as one call's at any thread count; a 4096 face is sixteen million texels.
fn encode_float_level_banded(level: &FloatLevel, encoding: TextureEncoding) -> Vec<u8> {
    let Some(variant) = encoding.variant() else {
        return encode_float_level(level, encoding);
    };
    const BAND_ROWS: u32 = 64;
    let (padded, width, _) = padded_rgba16f(level);
    let row = width as usize * 4;
    ackee_core::tasks::par_chunks(&padded, row * BAND_ROWS as usize, |_, band| {
        let rows = (band.len() / row) as u32;
        let mut blocks = vec![0; variant.blocks_byte_size(width, rows)];
        block_compression::encode::compress_rgba16(
            variant,
            band,
            &mut blocks,
            width,
            rows,
            width * 4,
        );
        blocks
    })
    .concat()
}

/// [`encode_level`] on the GPU: the same padding, `block_compression`'s compute encoder.
fn encode_level_on(
    jobs: &mut GpuJobs,
    level: &ImageData,
    encoding: TextureEncoding,
) -> Result<Vec<u8>, String> {
    // ASTC has no GPU encoder here: its blocks are the CPU's, on the workers.
    if encoding.astc_block().is_some() {
        return Ok(encode_level(level, encoding));
    }
    let Some(variant) = encoding.variant_for(&level.rgba8) else {
        return Ok(level.rgba8.clone());
    };
    let (padded, width, height) = padded_rgba8(level);
    crate::gpu_tools::compress_on(
        jobs,
        variant,
        crate::gpu_tools::BlockSource::Rgba8(&padded),
        width,
        height,
    )
}

/// [`encode_float_level`] on the GPU.
fn encode_float_level_on(
    jobs: &mut GpuJobs,
    level: &FloatLevel,
    encoding: TextureEncoding,
) -> Result<Vec<u8>, String> {
    let Some(variant) = encoding.variant() else {
        return Ok(encode_float_level(level, encoding));
    };
    let (padded, width, height) = padded_rgba16f(level);
    crate::gpu_tools::compress_on(
        jobs,
        variant,
        crate::gpu_tools::BlockSource::Rgba16f(bytemuck::cast_slice(&padded)),
        width,
        height,
    )
}

/// A source with its channels rearranged (and a DirectX normal map's green turned over) as
/// its settings ask.
fn remapped<'a>(source: &'a SourceImage, processing: &TextureProcessing) -> Cow<'a, SourceImage> {
    match processing.channels.is_some() || processing.flip_green {
        true => Cow::Owned(source.remap(processing.channels, processing.flip_green)),
        false => Cow::Borrowed(source),
    }
}

/// How close a block-compressed level encoded on the GPU must come to the CPU's encoding
/// of the same texels, in dB of decoded texels: the two encoders share an algorithm, and the
/// difference left is their floating point.
pub const GPU_BLOCK_PSNR: f64 = 45.0;

/// A floating-point texture's encoding on `target`: BC6H on the desktop where the size is whole
/// blocks, half floats otherwise and on phones.
fn float_encoding(target: TextureTarget, width: u32, height: u32) -> TextureEncoding {
    match target == TextureTarget::Bc && width.is_multiple_of(4) && height.is_multiple_of(4) {
        true => TextureEncoding::Bc6h,
        false => TextureEncoding::Rgba16f,
    }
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
) -> Planned {
    let blocks = compress && width.is_multiple_of(4) && height.is_multiple_of(4);
    let or_plain = |encoding: TextureEncoding| match (blocks, encoding.is_float()) {
        (true, _) => encoding,
        (false, true) => TextureEncoding::Rgba16f,
        (false, false) => TextureEncoding::Rgba8,
    };
    let auto = || {
        let picture = usage.color && !usage.normal && !usage.data && !usage.mask && !usage.sprite;
        if source.is_float() && picture && source.is_opaque() {
            or_plain(TextureEncoding::Bc6h)
        } else {
            usage.encoding(width, height, compress)
        }
    };
    let settled = |encoding| Planned {
        encoding,
        fallback: None,
    };
    match processing.compression {
        TextureCompression::Auto => settled(auto()),
        // The smallest format the texture's use and texels allow: BC4 for a map every use
        // reads red from, BC1 for an opaque eight-bit colour or data map if it passes
        // [`BC1_MIN_PSNR`] (settled once its top level is made), and otherwise what `Auto`
        // gives.
        TextureCompression::Small => {
            let fallback = auto();
            if !fallback.is_block_compressed() || fallback.is_float() {
                settled(fallback)
            } else if usage.is_red_only() {
                settled(TextureEncoding::Bc4)
            } else if fallback == TextureEncoding::Bc7 && source.is_opaque() {
                Planned {
                    encoding: TextureEncoding::Bc1,
                    fallback: Some(fallback),
                }
            } else {
                settled(fallback)
            }
        }
        TextureCompression::Bc7 => settled(or_plain(TextureEncoding::Bc7)),
        TextureCompression::Bc5 => settled(or_plain(TextureEncoding::Bc5)),
        TextureCompression::Bc6h => settled(or_plain(TextureEncoding::Bc6h)),
        TextureCompression::Bc1 => settled(or_plain(TextureEncoding::Bc1)),
        TextureCompression::Bc4 => settled(or_plain(TextureEncoding::Bc4)),
        TextureCompression::Uncompressed if source.is_float() => settled(TextureEncoding::Rgba16f),
        TextureCompression::Uncompressed => settled(TextureEncoding::Rgba8),
    }
}

/// How a texture's mip chain is made: its settings' filter and alpha cutoff, and, under the
/// Kaiser filter, a normal map's vectors renormalised at every level (Phase 75b). A texture
/// with no settings gets the plain box chain it always had.
fn mip_options(
    usage: TextureUsage,
    processing: &TextureProcessing,
    encoding: TextureEncoding,
) -> crate::mips::MipOptions {
    let normal_map = encoding == TextureEncoding::Bc5
        || (usage.normal && !usage.color && !usage.data && !usage.mask);
    crate::mips::MipOptions {
        filter: processing.mip_filter,
        normals: processing.mip_filter == crate::texture::MipFilter::Kaiser && normal_map,
        alpha_coverage: processing.alpha_coverage,
    }
}

/// A floating-point chain made as `options` say: the plain box or nearest chain, or
/// [`crate::mips::chain`]'s.
fn float_chain(top: FloatLevel, options: &crate::mips::MipOptions) -> Vec<FloatLevel> {
    match options.is_plain() {
        true => top.chain(options.filter),
        false => crate::mips::chain(top, options),
    }
}

/// How close BC1 must come to a texture's top level, in dB over its red, green and blue
/// bytes, for [`TextureCompression::Small`] to keep it (Phase 75a). BC7 on the same texels is
/// typically 42 to 48 dB and BC1 35 to 40 on painted or scanned game textures (BC1 is what
/// Unreal gives opaque colour by default); a map of fine colour noise, which BC1's four
/// colours a block cannot follow, falls well under this and keeps BC7.
pub const BC1_MIN_PSNR: f64 = 35.0;

enum LevelTexels {
    Rgba8(Vec<u8>),
    Rgba16f(Vec<f16>),
}

/// See [`CookedTexture::prepare_blocks`].
struct PreparedBlocks {
    width: u32,
    height: u32,
    encoding: TextureEncoding,
    /// Each level's texels, and its size in whole blocks' texels.
    levels: Vec<(LevelTexels, u32, u32)>,
}

impl PreparedBlocks {
    fn submit(&self, jobs: &mut GpuJobs) -> Result<crate::gpu_tools::PendingBlocks, String> {
        let levels: Vec<_> = self
            .levels
            .iter()
            .map(|(texels, width, height)| crate::gpu_tools::BlockLevel {
                variant: match texels {
                    LevelTexels::Rgba8(bytes) => self.encoding.variant_for(bytes),
                    LevelTexels::Rgba16f(_) => self.encoding.variant(),
                }
                .expect("only block-compressed textures are prepared"),
                source: match texels {
                    LevelTexels::Rgba8(bytes) => crate::gpu_tools::BlockSource::Rgba8(bytes),
                    LevelTexels::Rgba16f(halves) => {
                        crate::gpu_tools::BlockSource::Rgba16f(bytemuck::cast_slice(halves))
                    }
                },
                width: *width,
                height: *height,
            })
            .collect();
        crate::gpu_tools::submit_blocks(jobs, &levels)
    }

    fn finish(&self, pending: crate::gpu_tools::PendingBlocks) -> Result<CookedTexture, String> {
        Ok(CookedTexture {
            width: self.width,
            height: self.height,
            encoding: self.encoding,
            levels: pending.wait()?,
        })
    }
}

/// The encoding [`choose_encoding`] plans, and the one it falls back to if a trial fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Planned {
    encoding: TextureEncoding,
    /// Set while the encoding is BC1 on trial: what the texture gets if BC1 falls short of
    /// [`BC1_MIN_PSNR`] on its top level.
    fallback: Option<TextureEncoding>,
}

impl Planned {
    /// The encoding, once the top level the cooked texture starts at is known.
    fn settle(self, top: &ImageData) -> TextureEncoding {
        match self.fallback {
            Some(fallback) if trial_psnr(top, self.encoding) < BC1_MIN_PSNR => fallback,
            _ => self.encoding,
        }
    }
}

/// BC1's peak signal-to-noise ratio on `level`'s colour, in dB: infinite when exact.
pub fn bc1_psnr(level: &ImageData) -> f64 {
    trial_psnr(level, TextureEncoding::Bc1)
}

/// An encoding's peak signal-to-noise ratio on `level`'s colour, in dB: infinite when exact.
/// The trial a smallest format is kept by (BC1, and ASTC 8×8 on phones).
pub fn trial_psnr(level: &ImageData, encoding: TextureEncoding) -> f64 {
    let blocks = encode_level(level, encoding);
    let trial = CookedTexture {
        width: level.width,
        height: level.height,
        encoding,
        levels: vec![blocks],
    };
    let decoded = trial.decode_level(0);
    let (mut sum, mut count) = (0.0f64, 0usize);
    for (a, b) in decoded
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(level.rgba8.as_chunks::<4>().0)
    {
        for c in 0..3 {
            let d = (f64::from(a[c]) - f64::from(b[c])) / 255.0;
            sum += d * d;
            count += 1;
        }
    }
    match sum {
        0.0 => f64::INFINITY,
        sum => 10.0 * (count as f64 / sum).log10(),
    }
}

/// The largest a level of a streamed texture's **tail** is on either side: the levels a
/// streamed texture always keeps, stored inline in its cooked file (Phase 28i, ADR 0068).
///
/// 128 texels a side is 16 KiB of BC7 for the whole tail, which is nothing beside the levels
/// above it, and it is the floor a texture never streams below: a material always has
/// *something* to sample, so a frame never draws a hole while a level is on its way.
pub const STREAM_TAIL_SIZE: u32 = 128;

/// The smallest texture whose top levels stream by default (`[cook] stream_min_size`): one
/// whose larger side is at least this many texels. A smaller one has nothing above its tail.
pub const DEFAULT_STREAM_MIN_SIZE: u32 = 256;

/// Where a streamed texture's top levels are read from.
#[derive(Clone)]
pub enum MipSource {
    /// Side entries of the mounted pack, one per level: `<base>.m<level>`
    /// ([`StreamedTexture::level_name`]). A cooked texture's base is its own pack name, and an
    /// image cooked into a model is `<model>.i<image>`.
    Pack { base: std::sync::Arc<str> },
    /// The levels already in memory, level 0 first: a texture cooked at load time, or one a
    /// test made. Streaming one still saves the GPU memory; it costs the CPU's instead.
    Memory(std::sync::Arc<[Vec<u8>]>),
    /// The levels made again, all of them, each time some are read: a loose image file decoded
    /// and its chain built as it was at load (ADR 0161). Nothing above the tail is kept between
    /// reads, so a texture streamed from a loose file costs the CPU no more than one from a
    /// pack; a read costs a decode instead. What it makes is checked against the hashes taken
    /// at load like any other source's, so a file changed on disk since is refused, not drawn.
    Rebuild(RebuildLevels),
}

/// Makes a streamed texture's streamed levels again ([`MipSource::Rebuild`]): level 0 first,
/// as many as were streamed or more. Called on the VFS workers.
pub type RebuildLevels =
    std::sync::Arc<dyn Fn() -> Result<Vec<Vec<u8>>, String> + Send + Sync + 'static>;

impl std::fmt::Debug for MipSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pack { base } => f.debug_struct("Pack").field("base", base).finish(),
            Self::Memory(levels) => f.debug_tuple("Memory").field(&levels.len()).finish(),
            Self::Rebuild(_) => f.write_str("Rebuild"),
        }
    }
}

/// A cooked texture whose top levels are not loaded with it (Phase 28i, ADR 0068): the
/// renderer reads them as the frames ask for them and lets them go when its texture budget
/// needs the room.
///
/// The levels at most [`STREAM_TAIL_SIZE`] a side -- the **tail** -- are inline and always
/// resident. The levels above it each have a side entry in the pack, read whole through the
/// VFS, so a level is one read and nothing in a pack has to support a read of part of a file.
/// The cooked file records each streamed level's size and content hash, which is what lets a
/// texture be compared with another without reading either ([`PartialEq`] compares those and
/// the tail, never the source), and a pack store two identical levels once.
#[derive(Clone)]
pub struct StreamedTexture {
    pub width: u32,
    pub height: u32,
    pub encoding: TextureEncoding,
    /// The content hash (`ackee_vfs::content_hash`) and the byte size of each streamed level,
    /// level 0 first. Levels `0..streamed()` stream; the tail starts after them.
    pub streamed_levels: Vec<(u64, u64)>,
    /// The levels from `streamed()` down to 1×1, inline.
    pub tail: Vec<Vec<u8>>,
    pub source: MipSource,
}

impl std::fmt::Debug for StreamedTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamedTexture")
            .field("size", &(self.width, self.height))
            .field("encoding", &self.encoding)
            .field("streamed", &self.streamed_levels.len())
            .field("tail", &self.tail.len())
            .field("source", &self.source)
            .finish()
    }
}

impl PartialEq for StreamedTexture {
    /// The same texture: the same size, encoding, tail and streamed levels by size and content
    /// hash. Where the levels come from is not part of what the texture is.
    fn eq(&self, other: &Self) -> bool {
        (self.width, self.height, self.encoding) == (other.width, other.height, other.encoding)
            && self.streamed_levels == other.streamed_levels
            && self.tail == other.tail
    }
}

impl StreamedTexture {
    /// How many top levels of a `width` × `height` chain in `encoding` stream: every level
    /// larger than [`STREAM_TAIL_SIZE`] on either side, for a texture at least `min_size` on
    /// its larger side, and none otherwise. A block-compressed texture keeps whole blocks at
    /// the top of its tail -- a GPU cannot create a BC texture whose first level is not -- so
    /// a long thin one streams fewer levels, or none.
    pub fn streamed_count(
        width: u32,
        height: u32,
        encoding: TextureEncoding,
        min_size: u32,
    ) -> usize {
        if width.max(height) < min_size.max(STREAM_TAIL_SIZE * 2) {
            return 0;
        }
        let levels = crate::mip_level_count(width, height) as usize;
        let mut streamed = (0..levels)
            .take_while(|&level| {
                let (w, h) = mip_size(width, height, level);
                w.max(h) > STREAM_TAIL_SIZE
            })
            .count();
        if encoding.is_block_compressed() {
            while streamed > 0 {
                let (w, h) = mip_size(width, height, streamed);
                if encoding.whole_blocks(w, h) {
                    break;
                }
                streamed -= 1;
            }
        }
        streamed.min(levels - 1)
    }

    /// A cooked texture split for streaming, its top levels kept in memory, or `None` when
    /// none of its levels would stream (see [`Self::streamed_count`]) or its chain is not
    /// whole.
    pub fn from_cooked(texture: &CookedTexture, min_size: u32) -> Option<Self> {
        if texture.levels.len() != crate::mip_level_count(texture.width, texture.height) as usize {
            return None;
        }
        let streamed =
            Self::streamed_count(texture.width, texture.height, texture.encoding, min_size);
        if streamed == 0 {
            return None;
        }
        let levels: std::sync::Arc<[Vec<u8>]> = texture.levels[..streamed].to_vec().into();
        Some(Self {
            width: texture.width,
            height: texture.height,
            encoding: texture.encoding,
            streamed_levels: levels
                .iter()
                .map(|level| (ackee_vfs::content_hash(level), level.len() as u64))
                .collect(),
            tail: texture.levels[streamed..].to_vec(),
            source: MipSource::Memory(levels),
        })
    }

    /// How many bytes of levels it holds in memory: its tail, and its streamed levels where its
    /// source keeps them ([`MipSource::Memory`]).
    pub fn heap_bytes(&self) -> u64 {
        let tail: u64 = self.tail.iter().map(|l| l.len() as u64).sum();
        let kept: u64 = match &self.source {
            MipSource::Memory(levels) => levels.iter().map(|l| l.len() as u64).sum(),
            MipSource::Pack { .. } | MipSource::Rebuild(_) => 0,
        };
        tail + kept
    }

    /// Levels that stream.
    pub fn streamed(&self) -> usize {
        self.streamed_levels.len()
    }

    /// Every level, streamed and tail.
    pub fn level_count(&self) -> usize {
        self.streamed() + self.tail.len()
    }

    /// The size of a mip level in texels.
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        mip_size(self.width, self.height, level)
    }

    /// The pack name of a streamed level whose texture's side entries are named from `base`.
    pub fn level_name(base: &str, level: usize) -> String {
        format!("{base}.m{level}")
    }

    /// The same texture reading its streamed levels from the pack's side entries named from
    /// `base`.
    pub fn with_pack_base(mut self, base: &str) -> Self {
        self.source = MipSource::Pack { base: base.into() };
        self
    }

    /// A level's bytes: a tail level at once, a streamed one read from where the source says
    /// (a pack read, which blocks: the renderer calls this on the VFS workers). The size and
    /// content hash are checked against what the cook recorded.
    pub fn read_level(&self, level: usize) -> Result<Vec<u8>, String> {
        let streamed = self.streamed();
        if level >= streamed {
            return self
                .tail
                .get(level - streamed)
                .cloned()
                .ok_or_else(|| format!("the texture has no mip level {level}"));
        }
        let bytes = match &self.source {
            MipSource::Memory(levels) => levels
                .get(level)
                .cloned()
                .ok_or_else(|| format!("the texture has no mip level {level} in memory"))?,
            MipSource::Rebuild(_) => {
                return self
                    .read_levels(level..level + 1)
                    .map(|mut levels| levels.remove(0));
            }
            MipSource::Pack { base } => {
                let name = Self::level_name(base, level);
                ackee_vfs::read(&name).map_err(|e| format!("cannot read `{name}`: {e}"))?
            }
        };
        let (hash, size) = self.streamed_levels[level];
        if bytes.len() as u64 != size || ackee_vfs::content_hash(&bytes) != hash {
            return Err(format!(
                "mip level {level} is not the level the texture was cooked with"
            ));
        }
        Ok(bytes)
    }

    /// Levels `levels` (streamed or tail), finest first: [`Self::read_level`] for each, but a
    /// [`MipSource::Rebuild`] makes its levels once for the lot.
    pub fn read_levels(&self, levels: std::ops::Range<usize>) -> Result<Vec<Vec<u8>>, String> {
        let MipSource::Rebuild(rebuild) = &self.source else {
            return levels.map(|level| self.read_level(level)).collect();
        };
        let streamed = self.streamed();
        let made = if levels.start < streamed {
            rebuild()?
        } else {
            Vec::new()
        };
        levels
            .map(|level| {
                if level >= streamed {
                    return self.read_level(level);
                }
                let bytes = made
                    .get(level)
                    .ok_or_else(|| format!("the texture's source made no mip level {level}"))?;
                let (hash, size) = self.streamed_levels[level];
                if bytes.len() as u64 != size || ackee_vfs::content_hash(bytes) != hash {
                    return Err(format!(
                        "mip level {level} is not the level the texture was loaded with; its \
                         file has changed"
                    ));
                }
                Ok(bytes.clone())
            })
            .collect()
    }

    /// The same texture making its streamed levels again when they are read
    /// ([`MipSource::Rebuild`]), its levels in memory let go.
    pub fn with_rebuild(mut self, rebuild: RebuildLevels) -> Self {
        self.source = MipSource::Rebuild(rebuild);
        self
    }

    /// The whole texture, every streamed level read: what a renderer that does not stream
    /// uploads, which is exactly the cooked texture the split was made from.
    pub fn to_cooked(&self) -> Result<CookedTexture, String> {
        let mut levels = Vec::with_capacity(self.level_count());
        levels.extend(self.read_levels(0..self.streamed())?);
        levels.extend(self.tail.iter().cloned());
        let texture = CookedTexture {
            width: self.width,
            height: self.height,
            encoding: self.encoding,
            levels,
        };
        texture.validate()?;
        Ok(texture)
    }

    /// The tail as a cooked texture of its own: what a renderer has before any streamed level
    /// has arrived.
    pub fn tail_texture(&self) -> CookedTexture {
        let (width, height) = self.level_size(self.streamed());
        CookedTexture {
            width,
            height,
            encoding: self.encoding,
            levels: self.tail.clone(),
        }
    }

    /// Checks that the tail is complete and every level is sized for the encoding.
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err("texture has no texels".into());
        }
        let expected = crate::mip_level_count(self.width, self.height) as usize;
        if self.level_count() != expected || self.tail.is_empty() {
            return Err(format!(
                "streamed texture has {} mip levels, expected {expected}",
                self.level_count()
            ));
        }
        for (level, &(_, size)) in self.streamed_levels.iter().enumerate() {
            let (width, height) = self.level_size(level);
            if size != self.encoding.level_bytes(width, height) as u64 {
                return Err(format!("streamed mip level {level} has the wrong size"));
            }
        }
        let first = self.streamed();
        for (i, level) in self.tail.iter().enumerate() {
            let (width, height) = self.level_size(first + i);
            if level.len() != self.encoding.level_bytes(width, height) {
                return Err(format!("mip level {} has the wrong size", first + i));
            }
        }
        let (width, height) = self.level_size(first);
        if !self.encoding.whole_blocks(width, height) {
            return Err("a block-compressed tail does not start on whole blocks".into());
        }
        Ok(())
    }
}

/// A texture as loaded: a decoded image, a cooked texture from a pack, or a cooked texture
/// whose top levels stream (Phase 28i).
#[derive(Debug, Clone, PartialEq)]
pub enum TextureData {
    Image(ImageData),
    Cooked(CookedTexture),
    Streamed(StreamedTexture),
}

impl TextureData {
    /// How many bytes of texels it holds in memory: a decoded image's, every level of a cooked
    /// texture, and a streamed texture's tail and whatever levels its source keeps in memory
    /// ([`MipSource::Memory`]; a pack or a rebuild keeps none).
    pub fn heap_bytes(&self) -> u64 {
        match self {
            Self::Image(image) => image.rgba8.len() as u64,
            Self::Cooked(texture) => texture.levels.iter().map(|l| l.len() as u64).sum(),
            Self::Streamed(texture) => texture.heap_bytes(),
        }
    }

    pub fn width(&self) -> u32 {
        match self {
            Self::Image(image) => image.width,
            Self::Cooked(texture) => texture.width,
            Self::Streamed(texture) => texture.width,
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            Self::Image(image) => image.height,
            Self::Cooked(texture) => texture.height,
            Self::Streamed(texture) => texture.height,
        }
    }

    /// The full-size image (decoded from a cooked texture's first level). A streamed texture
    /// reads its first level; if that read fails it gives the top of its tail, and says why.
    pub fn image(&self) -> Cow<'_, ImageData> {
        match self {
            Self::Image(image) => Cow::Borrowed(image),
            Self::Cooked(texture) => Cow::Owned(texture.decode_level(0)),
            Self::Streamed(texture) => Cow::Owned(match texture.to_cooked() {
                Ok(cooked) => cooked.decode_level(0),
                Err(error) => {
                    ackee_core::log::warn!(%error, "a streamed texture's top level is missing");
                    texture.tail_texture().decode_level(0)
                }
            }),
        }
    }

    /// The texture with every level in memory: a streamed one has its streamed levels read
    /// (blocking), which is what a path that does not stream -- the Downlevel tier, terrain,
    /// a renderer with no texture budget -- uploads. Anything else is returned as it is.
    pub fn resolved(&self) -> Result<Cow<'_, TextureData>, String> {
        match self {
            Self::Streamed(texture) => Ok(Cow::Owned(Self::Cooked(texture.to_cooked()?))),
            other => Ok(Cow::Borrowed(other)),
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
    /// A texture that streams by making its levels again keeps none of them, reads the same
    /// levels as one that kept them, makes them once a read, and refuses levels that changed.
    #[test]
    fn a_rebuilt_texture_keeps_no_levels_and_reads_what_was_kept() {
        let image = gradient(512, 256);
        let levels: Vec<Vec<u8>> = image
            .mip_chain(ColorSpace::Srgb)
            .into_iter()
            .map(|level| level.rgba8)
            .collect();
        let cooked = CookedTexture {
            width: 512,
            height: 256,
            encoding: TextureEncoding::Rgba8,
            levels: levels.clone(),
        };
        let kept = StreamedTexture::from_cooked(&cooked, DEFAULT_STREAM_MIN_SIZE).unwrap();
        let streamed = kept.streamed();
        assert_eq!(
            streamed, 2,
            "512 and 256 stream; 128 and under are the tail"
        );
        assert!(TextureData::Streamed(kept.clone()).heap_bytes() > (512 * 256 * 4) as u64);

        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let made = {
            let (calls, levels) = (calls.clone(), levels.clone());
            move || {
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(levels.clone())
            }
        };
        let rebuilt = kept.clone().with_rebuild(std::sync::Arc::new(made));
        let tail: u64 = rebuilt.tail.iter().map(|l| l.len() as u64).sum();
        assert_eq!(rebuilt.heap_bytes(), tail, "only the tail stays");
        assert_eq!(
            rebuilt, kept,
            "the same texture, wherever its levels come from"
        );
        let all = 0..rebuilt.level_count();
        assert_eq!(rebuilt.read_levels(all.clone()).unwrap(), levels);
        assert_eq!(kept.read_levels(all).unwrap(), levels);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(rebuilt.read_level(1).unwrap(), levels[1]);
        assert_eq!(rebuilt.read_level(streamed).unwrap(), levels[streamed]);
        assert_eq!(rebuilt.to_cooked().unwrap(), cooked);

        // A file that changed since: its levels are not the ones the texture was loaded with.
        let changed = kept.with_rebuild(std::sync::Arc::new(|| {
            Ok(gradient(512, 256)
                .mip_chain(ColorSpace::Linear)
                .into_iter()
                .map(|level| level.rgba8.iter().map(|v| v ^ 1).collect())
                .collect())
        }));
        assert!(changed.read_levels(0..1).is_err());
        assert!(
            changed.read_levels(streamed..streamed + 1).is_ok(),
            "the tail is kept"
        );
    }
}
