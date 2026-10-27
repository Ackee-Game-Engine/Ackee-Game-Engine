//! Texture sources beyond PNG and JPEG, and what a texture's settings do to its cook: the
//! formats decode, 16-bit sources keep their precision down the mip chain, BC6H round-trips a
//! high dynamic range picture, size limits drop whole levels, and a flipped DirectX normal
//! map is its OpenGL twin.

use std::io::Cursor;
use std::path::Path;

use ackee_asset::{
    ChannelSource, ColorSpace, CookedTexture, ImageData, MipFilter, SourceImage, SourceTexels,
    TextureCompression, TextureEncoding, TextureProcessing, TextureUsage, cooked,
};

const COLOR: TextureUsage = TextureUsage {
    color: true,
    normal: false,
    data: false,
    sprite: false,
    mask: false,
};
const NORMAL: TextureUsage = TextureUsage {
    color: false,
    normal: true,
    data: false,
    sprite: false,
    mask: false,
};
const DATA: TextureUsage = TextureUsage {
    color: false,
    normal: false,
    data: true,
    sprite: false,
    mask: false,
};

/// A smooth, slightly noisy picture, `width` × `height`.
fn picture(width: u32, height: u32) -> ImageData {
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

fn encode(image: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn rgba8(image: &ImageData) -> image::DynamicImage {
    image::DynamicImage::ImageRgba8(
        image::RgbaImage::from_raw(image.width, image.height, image.rgba8.clone()).unwrap(),
    )
}

#[test]
fn tga_tiff_webp_and_exr_decode() {
    let image = picture(16, 8);
    for (name, format) in [
        ("wood.tga", image::ImageFormat::Tga),
        ("wood.tif", image::ImageFormat::Tiff),
        ("wood.webp", image::ImageFormat::WebP),
    ] {
        let bytes = encode(rgba8(&image), format);
        let decoded = ackee_asset::decode_image(Path::new(name), &bytes).unwrap();
        assert_eq!(decoded, image, "{name}");
        assert!(ackee_asset::is_texture_file(Path::new(name)));
    }

    // Floating point stays floating point, and reads as linear light.
    let hdr: Vec<f32> = (0..16 * 8)
        .flat_map(|i| [i as f32 / 16.0, 0.5, 0.0, 1.0])
        .collect();
    let exr = image::DynamicImage::ImageRgba32F(
        image::Rgba32FImage::from_raw(16, 8, hdr.clone()).unwrap(),
    );
    let bytes = encode(exr, image::ImageFormat::OpenExr);
    let source = SourceImage::decode(Path::new("glow.exr"), &bytes).unwrap();
    assert!(source.is_float() && source.is_opaque());
    assert_eq!(source.texels, SourceTexels::Rgba32F(hdr));
    // As eight bits it is sRGB colour: linear 0.5 is 188, and 7.9 is white.
    let decoded = ackee_asset::decode_image(Path::new("glow.exr"), &bytes).unwrap();
    assert_eq!(decoded.pixel(0, 0), [0, 188, 0, 255]);
    assert_eq!(decoded.pixel(15, 7), [255, 188, 0, 255]);
}

#[test]
fn sixteen_bit_mips_keep_their_precision() {
    // Fine steps: every texel differs from its neighbours by less than an eight-bit step.
    let (width, height) = (32u32, 32u32);
    let values: Vec<u16> = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (i % width, i / width);
            let v = (20000 + x * 97 + y * 61 + (x * y) % 131) as u16;
            [v, v / 2, 65535 - v, 65535]
        })
        .collect();
    let png = encode(
        image::DynamicImage::ImageRgba16(
            image::ImageBuffer::from_raw(width, height, values.clone()).unwrap(),
        ),
        image::ImageFormat::Png,
    );
    let source = SourceImage::decode(Path::new("height.png"), &png).unwrap();
    assert!(source.is_high_precision() && !source.is_float());

    let cooked = CookedTexture::cook_source(&source, DATA, &TextureProcessing::default(), false);
    assert_eq!(cooked.encoding, TextureEncoding::Rgba8);
    cooked.validate().unwrap();

    // The reference: every level averaged from the full-precision values, rounded once.
    let mut reference: Vec<f64> = values.iter().map(|&v| f64::from(v) / 65535.0).collect();
    let (mut w, mut h) = (width as usize, height as usize);
    let truncated_chain = source
        .to_rgba8(ColorSpace::Linear)
        .mip_chain(ColorSpace::Linear);
    let (mut ours, mut truncated) = (0.0f64, 0.0f64);
    for (level, bytes) in cooked.levels.iter().enumerate() {
        for (i, &byte) in bytes.iter().enumerate() {
            let exact = reference[i] * 255.0;
            ours = ours.max((f64::from(byte) - exact).abs());
            truncated = truncated.max((f64::from(truncated_chain[level].rgba8[i]) - exact).abs());
        }
        if w == 1 && h == 1 {
            break;
        }
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = vec![0.0; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let at =
                        |x: usize, y: usize| reference[(y.min(h - 1) * w + x.min(w - 1)) * 4 + c];
                    next[(y * nw + x) * 4 + c] = (at(2 * x, 2 * y)
                        + at(2 * x + 1, 2 * y)
                        + at(2 * x, 2 * y + 1)
                        + at(2 * x + 1, 2 * y + 1))
                        / 4.0;
                }
            }
        }
        (reference, w, h) = (next, nw, nh);
    }
    // Rounded once: never more than half a step out. Rounded first and then averaged, the
    // small levels drift further than that.
    assert!(ours <= 0.5 + 1e-3, "{ours}");
    assert!(truncated > ours, "{truncated} against {ours}");
}

#[test]
fn eight_bit_sources_cook_exactly_as_they_always_have() {
    let image = picture(64, 32);
    let source = SourceImage::from(image.clone());
    for usage in [COLOR, NORMAL, DATA] {
        for compress in [true, false] {
            assert_eq!(
                CookedTexture::cook_source(&source, usage, &TextureProcessing::default(), compress),
                CookedTexture::cook(&image, usage, compress),
            );
        }
    }
}

#[test]
fn a_flipped_directx_normal_map_is_its_opengl_twin() {
    let opengl = picture(32, 32);
    let mut directx = opengl.clone();
    for texel in directx.rgba8.as_chunks_mut::<4>().0 {
        texel[1] = 255 - texel[1];
    }
    let flip = TextureProcessing {
        flip_green: true,
        ..Default::default()
    };
    for compress in [true, false] {
        let twin = CookedTexture::cook(&opengl, NORMAL, compress);
        let flipped = CookedTexture::cook_source(
            &SourceImage::from(directx.clone()),
            NORMAL,
            &flip,
            compress,
        );
        assert_eq!(flipped, twin);
    }
    // And a channel map can do the same.
    let channels = TextureProcessing {
        channels: Some([
            ChannelSource::Red,
            ChannelSource::InvertedGreen,
            ChannelSource::Blue,
            ChannelSource::Alpha,
        ]),
        ..Default::default()
    };
    assert_eq!(
        CookedTexture::cook_source(&SourceImage::from(directx), NORMAL, &channels, true),
        CookedTexture::cook(&opengl, NORMAL, true)
    );
}

#[test]
fn size_limits_drop_whole_levels() {
    // A stand-in for an 8K texture: the arithmetic is the same at any power of two.
    let image = picture(64, 64);
    let full = CookedTexture::cook(&image, COLOR, true);

    // The Full tier's limit, applied by the cook: the same chain from the next level down.
    let limited = CookedTexture::cook_source(
        &SourceImage::from(image.clone()),
        COLOR,
        &TextureProcessing {
            max_size: Some(32),
            ..Default::default()
        },
        true,
    );
    assert_eq!((limited.width, limited.height), (32, 32));
    assert_eq!(limited.levels, full.levels[1..]);
    limited.validate().unwrap();

    // The Downlevel tier's, applied at load: the top level left out, nothing else touched.
    let downlevel = full.limited_to(32);
    assert_eq!((downlevel.width, downlevel.height), (32, 32));
    assert_eq!(downlevel.encoding, TextureEncoding::Bc7);
    assert_eq!(downlevel.levels, full.levels[1..]);
    downlevel.validate().unwrap();
    assert!(matches!(full.limited_to(64), std::borrow::Cow::Borrowed(_)));

    // Below a whole block, the levels are decoded rather than handed to the GPU as blocks.
    let tiny = full.limited_to(2);
    assert_eq!(
        (tiny.width, tiny.height, tiny.encoding),
        (2, 2, TextureEncoding::Rgba8)
    );
    assert_eq!(tiny.levels.len(), 2);
    tiny.validate().unwrap();
}

#[test]
fn nearest_mips_keep_painted_values() {
    let mask = ImageData {
        width: 2,
        height: 2,
        rgba8: [
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 255, 255],
            [0, 255, 0, 255],
        ]
        .as_flattened()
        .to_vec(),
    };
    let nearest = CookedTexture::cook_source(
        &SourceImage::from(mask),
        DATA,
        &TextureProcessing {
            mip_filter: MipFilter::Nearest,
            compression: TextureCompression::Uncompressed,
            ..Default::default()
        },
        true,
    );
    assert_eq!(nearest.levels[1], [255, 0, 0, 255]);
}

/// A high dynamic range picture: a warm glow up to eight times white, on a dim blue ground.
/// Like any real light its channels move together, which is what a block format that shares
/// one index between channels is built for.
fn glow(width: u32, height: u32, alpha: f32) -> SourceImage {
    let texels = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (
                (i % width) as f32 / width as f32,
                (i / width) as f32 / height as f32,
            );
            let intensity = 8.0 * x * x * (0.5 + 0.5 * y);
            [intensity, 0.6 * intensity, 0.3 * intensity + 0.05, alpha]
        })
        .collect();
    SourceImage {
        width,
        height,
        texels: SourceTexels::Rgba32F(texels),
    }
}

fn halves(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&h| block_compression::half::f16::from_bits(u16::from_le_bytes(h)).to_f32())
        .collect()
}

#[test]
fn bc6h_round_trips_a_high_dynamic_range_picture() {
    let source = glow(32, 16, 1.0);
    let SourceTexels::Rgba32F(expected) = &source.texels else {
        unreachable!()
    };
    let bc6h = CookedTexture::cook_source(&source, COLOR, &TextureProcessing::default(), true);
    assert_eq!(bc6h.encoding, TextureEncoding::Bc6h);
    bc6h.validate().unwrap();
    assert_eq!(bc6h.levels[0].len(), 32 * 16, "one byte per texel");

    // Through the pack format and back.
    let bc6h = cooked::decode_texture(&cooked::encode_texture(&bc6h)).unwrap();
    let decoded = halves(&bc6h.decode_level_rgba16f(0));
    let mut worst = 0.0f32;
    for (texel, (got, want)) in decoded
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .enumerate()
    {
        for c in 0..3 {
            let error = (got[c] - want[c]).abs() / want[c].max(1.0);
            worst = worst.max(error);
            assert!(
                error < 0.05,
                "texel {texel} channel {c}: {} against {}",
                got[c],
                want[c]
            );
        }
    }
    assert!(
        worst > 0.0,
        "BC6H is lossy; an exact result means it was not used"
    );

    // Uncompressed, the same picture is half floats, exact to their precision.
    let plain = CookedTexture::cook_source(&source, COLOR, &TextureProcessing::default(), false);
    assert_eq!(plain.encoding, TextureEncoding::Rgba16f);
    plain.validate().unwrap();
    for (got, want) in halves(&plain.levels[0]).iter().zip(expected) {
        assert!(
            (got - want).abs() <= want.abs() / 1024.0,
            "{got} against {want}"
        );
    }
    assert_eq!(
        cooked::decode_texture(&cooked::encode_texture(&plain)).unwrap(),
        plain
    );

    // A picture with alpha keeps it, in BC7; a data map is never BC6H.
    let masked = CookedTexture::cook_source(&glow(32, 16, 0.5), COLOR, &Default::default(), true);
    assert_eq!(masked.encoding, TextureEncoding::Bc7);
    let data = CookedTexture::cook_source(&source, DATA, &Default::default(), true);
    assert_eq!(data.encoding, TextureEncoding::Bc7);
    // And asked for, an eight-bit picture can have it too.
    let asked = CookedTexture::cook_source(
        &SourceImage::from(picture(16, 16)),
        COLOR,
        &TextureProcessing {
            compression: TextureCompression::Bc6h,
            ..Default::default()
        },
        true,
    );
    assert_eq!(asked.encoding, TextureEncoding::Bc6h);
    // A preview decodes it as sRGB colour, near the picture it came from. Not as near as BC7
    // gets: BC6H has one index a texel for all three channels, and this picture's red and
    // green run across each other.
    let preview = asked.decode_level(0);
    let original = picture(16, 16);
    let errors: Vec<u8> = preview
        .rgba8
        .iter()
        .zip(&original.rgba8)
        .map(|(a, b)| a.abs_diff(*b))
        .collect();
    let mean = errors.iter().map(|&e| f64::from(e)).sum::<f64>() / errors.len() as f64;
    assert!(mean <= 4.0, "{mean}");
    assert!(errors.iter().all(|&e| e <= 32));
}
