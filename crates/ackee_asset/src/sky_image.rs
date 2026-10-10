//! Cube maps and floating-point images in the containers HDR tools write (Phase 50a): KTX2
//! and DDS, read for a sky's image.
//!
//! A sky can be painted or captured as a cube map rather than as an equirectangular image, and
//! the tools that make cube maps (cmftStudio, AMD's Compressonator, NVIDIA's Texture Tools,
//! `toktx`, Blender's bakers) write them as `.ktx2` or `.dds`. Only the first mip of each face
//! is read: the cook makes every other level itself, as it does from any image.
//!
//! Formats read: half and single floats (RGBA or RGB), the packed `B10G11R11` and `E5B9G9R9`
//! floats, and BC6H (unsigned and signed). A KTX2 file must not be supercompressed (zstd needs a
//! C library the web build cannot link); a tool asked to write it plain does so.
//!
//! Faces are in the order both formats store them, +X, -X, +Y, -Y, +Z, -Z, and each is used as
//! it is stored: that is the layout GPUs sample cube maps in, and the layout
//! [`CubeMap`](crate::environment::CubeMap) keeps, so a cube map that looks right in the tool that
//! wrote it looks right here.

use block_compression::half::f16;

use crate::environment::{CubeMap, HdrImage};

/// What a KTX2 or DDS file held: six faces, or one image (an equirectangular sky).
#[derive(Debug, Clone)]
pub enum ContainerImage {
    Cube(CubeMap),
    Flat(HdrImage),
}

/// How the texels of the first level are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Texels {
    Rgba16f,
    Rgb16f,
    Rgba32f,
    Rgb32f,
    /// `B10G11R11_UFLOAT_PACK32` (DXGI's `R11G11B10_FLOAT`): red in the low bits.
    Rg11b10f,
    /// `E5B9G9R9_UFLOAT_PACK32` (DXGI's `R9G9B9E5_SHAREDEXP`): red in the low bits.
    Rgb9e5,
    Bc6h {
        signed: bool,
    },
}

impl Texels {
    /// Bytes a `width` × `height` image takes.
    fn bytes(self, width: u32, height: u32) -> usize {
        let texels = width as usize * height as usize;
        match self {
            Self::Rgba16f => texels * 8,
            Self::Rgb16f => texels * 6,
            Self::Rgba32f => texels * 16,
            Self::Rgb32f => texels * 12,
            Self::Rg11b10f | Self::Rgb9e5 => texels * 4,
            Self::Bc6h { .. } => width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16,
        }
    }

    /// The image's texels as linear floats, rows from the top.
    fn decode(self, data: &[u8], width: u32, height: u32) -> Vec<[f32; 3]> {
        let half = |b: &[u8]| f16::from_bits(u16::from_le_bytes([b[0], b[1]])).to_f32();
        let single = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        match self {
            Self::Rgba16f => data
                .as_chunks::<8>()
                .0
                .iter()
                .map(|t| [half(&t[0..]), half(&t[2..]), half(&t[4..])])
                .collect(),
            Self::Rgb16f => data
                .as_chunks::<6>()
                .0
                .iter()
                .map(|t| [half(&t[0..]), half(&t[2..]), half(&t[4..])])
                .collect(),
            Self::Rgba32f => data
                .as_chunks::<16>()
                .0
                .iter()
                .map(|t| [single(&t[0..]), single(&t[4..]), single(&t[8..])])
                .collect(),
            Self::Rgb32f => data
                .as_chunks::<12>()
                .0
                .iter()
                .map(|t| [single(&t[0..]), single(&t[4..]), single(&t[8..])])
                .collect(),
            Self::Rg11b10f => data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|t| {
                    let v = word(t);
                    [
                        small_float(v & 0x7ff, 6),
                        small_float((v >> 11) & 0x7ff, 6),
                        small_float((v >> 22) & 0x3ff, 5),
                    ]
                })
                .collect(),
            Self::Rgb9e5 => data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|t| {
                    let v = word(t);
                    let scale = 2f32.powi((v >> 27) as i32 - 15 - 9);
                    [
                        (v & 0x1ff) as f32 * scale,
                        ((v >> 9) & 0x1ff) as f32 * scale,
                        ((v >> 18) & 0x1ff) as f32 * scale,
                    ]
                })
                .collect(),
            Self::Bc6h { signed } => {
                let blocks_wide = width.div_ceil(4) as usize;
                let mut rgb = vec![[0.0f32; 3]; width as usize * height as usize];
                for (index, block) in data.as_chunks::<16>().0.iter().enumerate() {
                    let mut texels = [0.0f32; 48];
                    block_compression::decode::decode_block_bc6h_float(
                        block,
                        &mut texels,
                        12,
                        signed,
                    );
                    let (bx, by) = (index % blocks_wide * 4, index / blocks_wide * 4);
                    for y in 0..4 {
                        for x in 0..4 {
                            let (px, py) = (bx + x, by + y);
                            if px < width as usize && py < height as usize {
                                let at = y * 12 + x * 3;
                                rgb[py * width as usize + px] =
                                    [texels[at], texels[at + 1], texels[at + 2]];
                            }
                        }
                    }
                }
                rgb
            }
        }
    }
}

/// An unsigned float of a 5-bit exponent and `mantissa_bits` of mantissa, as the packed
/// formats store them (no sign).
fn small_float(bits: u32, mantissa_bits: u32) -> f32 {
    let exponent = bits >> mantissa_bits;
    let mantissa = bits & ((1 << mantissa_bits) - 1);
    let scale = (1u32 << mantissa_bits) as f32;
    match exponent {
        0 => mantissa as f32 / scale * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1.0 + mantissa as f32 / scale) * 2f32.powi(e as i32 - 15),
    }
}

/// The faces (or the one image) of the first level, decoded.
fn assemble(
    texels: Texels,
    width: u32,
    height: u32,
    faces: u32,
    level: &[u8],
    face_stride: usize,
) -> Result<ContainerImage, String> {
    let face_bytes = texels.bytes(width, height);
    let decode = |face: usize| -> Result<Vec<[f32; 3]>, String> {
        let start = face * face_stride;
        let bytes = level
            .get(start..start + face_bytes)
            .ok_or("the file ends inside its first level")?;
        Ok(texels.decode(bytes, width, height))
    };
    match faces {
        6 => {
            if width != height {
                return Err(format!(
                    "a cube map's faces are square, not {width}x{height}"
                ));
            }
            let mut all = Vec::with_capacity(6 * face_bytes);
            for face in 0..6 {
                all.extend(decode(face)?);
            }
            Ok(ContainerImage::Cube(CubeMap {
                size: width,
                texels: all,
            }))
        }
        1 => Ok(ContainerImage::Flat(HdrImage {
            width,
            height,
            rgb: decode(0)?,
        })),
        n => Err(format!("{n} faces: neither an image nor a cube map")),
    }
}

/// Reads a KTX2 file's first level.
pub fn decode_ktx2(bytes: &[u8]) -> Result<ContainerImage, String> {
    let reader = ktx2::Reader::new(bytes).map_err(|e| format!("not a KTX2 file: {e:?}"))?;
    let header = reader.header();
    if header.supercompression_scheme.is_some() {
        return Err(
            "the KTX2 file is supercompressed; write it without supercompression (toktx \
             without --zcmp)"
                .into(),
        );
    }
    if header.pixel_depth > 1 || header.layer_count > 1 {
        return Err("a 3D or array KTX2 is not a sky".into());
    }
    let format = header.format.map_or(0, |f| f.value());
    let texels = match format {
        97 => Texels::Rgba16f,
        90 => Texels::Rgb16f,
        109 => Texels::Rgba32f,
        106 => Texels::Rgb32f,
        122 => Texels::Rg11b10f,
        123 => Texels::Rgb9e5,
        143 => Texels::Bc6h { signed: false },
        144 => Texels::Bc6h { signed: true },
        other => {
            return Err(format!(
                "KTX2 format {other} is not a floating-point format a sky can be read from \
                 (half or single floats, B10G11R11, E5B9G9R9 or BC6H)"
            ));
        }
    };
    let (width, height) = (header.pixel_width, header.pixel_height.max(1));
    let level = reader
        .levels()
        .next()
        .ok_or("the KTX2 file has no levels")?;
    // A level holds its faces one after another, each padded to a multiple of 4 bytes, which
    // every format here already is.
    let face_stride = texels.bytes(width, height);
    assemble(
        texels,
        width,
        height,
        header.face_count,
        level.data,
        face_stride,
    )
}

const DDS_MAGIC: &[u8; 4] = b"DDS ";
/// `DDSCAPS2_CUBEMAP`, and the DX10 header's `D3D11_RESOURCE_MISC_TEXTURECUBE`.
const DDS_CUBEMAP: u32 = 0x200;
const DX10_TEXTURECUBE: u32 = 0x4;

/// Reads a DDS file's first level.
pub fn decode_dds(bytes: &[u8]) -> Result<ContainerImage, String> {
    let word = |at: usize| -> Result<u32, String> {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "the DDS header is truncated".to_string())
    };
    if bytes.get(0..4) != Some(DDS_MAGIC) || word(4)? != 124 {
        return Err("not a DDS file".into());
    }
    let (height, width) = (word(12)?, word(16)?);
    let mips = word(28)?.max(1);
    let four_cc = word(84)?;
    let caps2 = word(112)?;
    let (texels, cube, data_start, array) = if four_cc == u32::from_le_bytes(*b"DX10") {
        let dxgi = word(128)?;
        let texels = match dxgi {
            10 => Texels::Rgba16f,
            2 => Texels::Rgba32f,
            6 => Texels::Rgb32f,
            26 => Texels::Rg11b10f,
            67 => Texels::Rgb9e5,
            95 => Texels::Bc6h { signed: false },
            96 => Texels::Bc6h { signed: true },
            other => {
                return Err(format!(
                    "DXGI format {other} is not a floating-point format a sky can be read from"
                ));
            }
        };
        let cube = word(136)? & DX10_TEXTURECUBE != 0;
        (texels, cube, 148usize, word(140)?.max(1))
    } else {
        // The legacy header names float formats by their D3DFORMAT number.
        let texels = match four_cc {
            113 => Texels::Rgba16f,
            116 => Texels::Rgba32f,
            other => {
                return Err(format!(
                    "DDS format {other:#x} is not a floating-point format a sky can be read \
                     from; write it as RGBA16F, RGBA32F or BC6H"
                ));
            }
        };
        (texels, caps2 & DDS_CUBEMAP != 0, 128usize, 1)
    };
    if array > 1 {
        return Err("an array DDS is not a sky".into());
    }
    // DDS stores each face whole, every mip of it, before the next face.
    let mut face_stride = 0;
    let (mut w, mut h) = (width, height);
    for _ in 0..mips {
        face_stride += texels.bytes(w, h);
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    let faces = if cube { 6 } else { 1 };
    if cube && caps2 & 0xfc00 != 0xfc00 && four_cc != u32::from_le_bytes(*b"DX10") {
        return Err("a DDS cube map with some of its faces missing is not a sky".into());
    }
    let level = bytes
        .get(data_start..)
        .ok_or("the DDS file has no texels")?;
    assemble(texels, width, height, faces, level, face_stride)
}

/// Writes a cube map (or an image, `faces` 1) as an uncompressed RGBA16F KTX2: for tests, and
/// for a tool that wants to hand the engine a cube it computed.
pub fn encode_ktx2_rgba16f(width: u32, height: u32, faces: &[Vec<[f32; 3]>]) -> Vec<u8> {
    let mut data = Vec::new();
    for face in faces {
        for t in face {
            for &c in t {
                data.extend_from_slice(&f16::from_f32(c).to_bits().to_le_bytes());
            }
            data.extend_from_slice(&f16::ONE.to_bits().to_le_bytes());
        }
    }
    // The header, one level's index, then a data format descriptor of no blocks (its length
    // field only), and the level.
    let index_end = 80 + 24;
    let dfd_offset = index_end as u32;
    let dfd_length = 4u32;
    let level_offset = u64::from(dfd_offset + dfd_length).next_multiple_of(8);
    let mut out = Vec::with_capacity(level_offset as usize + data.len());
    out.extend_from_slice(&[
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ]);
    for v in [
        97u32,
        2,
        width,
        height,
        0,
        0,
        faces.len() as u32,
        1,
        0,
        dfd_offset,
        dfd_length,
        0,
        0,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&level_offset.to_le_bytes());
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&dfd_length.to_le_bytes());
    out.resize(level_offset as usize, 0);
    out.extend_from_slice(&data);
    out
}

/// Writes six faces as a DX10 DDS cube map of RGBA16F, one mip: the same, for DDS.
pub fn encode_dds_rgba16f(size: u32, faces: &[Vec<[f32; 3]>; 6]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(DDS_MAGIC);
    let mut header = [0u32; 31];
    header[0] = 124;
    // CAPS, HEIGHT, WIDTH, PIXELFORMAT
    header[1] = 0x1 | 0x2 | 0x4 | 0x1000;
    header[2] = size;
    header[3] = size;
    header[4] = size * 8;
    header[6] = 1;
    // The pixel format: a FourCC of DX10.
    header[18] = 32;
    header[19] = 0x4;
    header[20] = u32::from_le_bytes(*b"DX10");
    // CAPS: complex, texture; CAPS2: a cube map with all six faces.
    header[26] = 0x8 | 0x1000;
    header[27] = DDS_CUBEMAP | 0xfc00;
    for v in header {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // DXGI_FORMAT_R16G16B16A16_FLOAT, a 2D texture, a cube, one element.
    for v in [10u32, 3, DX10_TEXTURECUBE, 1, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for face in faces {
        for t in face {
            for &c in t {
                out.extend_from_slice(&f16::from_f32(c).to_bits().to_le_bytes());
            }
            out.extend_from_slice(&f16::ONE.to_bits().to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_floats_decode() {
        // 1.0 in an 11-bit float: exponent 15, mantissa 0.
        assert_eq!(small_float(15 << 6, 6), 1.0);
        assert_eq!(small_float((16 << 6) | 32, 6), 3.0);
        assert_eq!(small_float(15 << 5, 5), 1.0);
        // E5B9G9R9: 1.0 is a mantissa of 256 with exponent 16 (2^(16 - 15 - 9) * 256 = 1).
        let one = 256u32 | (256 << 9) | (256 << 18) | (16 << 27);
        let decoded = Texels::Rgb9e5.decode(&one.to_le_bytes(), 1, 1);
        assert_eq!(decoded, vec![[1.0, 1.0, 1.0]]);
    }

    #[test]
    fn written_containers_read_back() {
        let size = 4;
        let faces: [Vec<[f32; 3]>; 6] =
            std::array::from_fn(|f| (0..16).map(|i| [f as f32, i as f32 * 0.5, 2.0]).collect());
        for bytes in [
            encode_ktx2_rgba16f(size, size, &faces),
            encode_dds_rgba16f(size, &faces),
        ] {
            let read = match bytes.starts_with(b"DDS ") {
                true => decode_dds(&bytes),
                false => decode_ktx2(&bytes),
            };
            let ContainerImage::Cube(cube) = read.unwrap() else {
                panic!("a cube");
            };
            assert_eq!(cube.size, size);
            assert_eq!(cube.texels[16 * 3 + 5], [3.0, 2.5, 2.0]);
        }
        let flat = encode_ktx2_rgba16f(4, 2, &[vec![[1.0, 2.0, 4.0]; 8]]);
        let ContainerImage::Flat(image) = decode_ktx2(&flat).unwrap() else {
            panic!("an image");
        };
        assert_eq!((image.width, image.height), (4, 2));
        assert!(decode_dds(b"DDS nothing").is_err());
        assert!(decode_ktx2(b"no").is_err());
    }
}
