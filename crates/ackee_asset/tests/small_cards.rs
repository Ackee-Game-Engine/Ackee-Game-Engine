//! Phase 75: textures for small cards. BC4 and BC1 where a texture's settings ask for the
//! smallest format (75a), and the better mips: a Kaiser filter for colour, normal maps
//! renormalised at every level and alpha coverage kept for masked foliage (75b).

use ackee_asset::{
    BC1_MIN_PSNR, ColorSpace, CookedTexture, ImageData, MipFilter, SourceImage, TextureCompression,
    TextureEncoding, TextureProcessing, TextureUsage, bc1_psnr, cooked,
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
const MASK: TextureUsage = TextureUsage {
    color: false,
    normal: false,
    data: false,
    sprite: false,
    mask: true,
};

fn small() -> TextureProcessing {
    TextureProcessing {
        compression: TextureCompression::Small,
        ..Default::default()
    }
}

/// A smooth picture: gradients a block can follow.
fn smooth(width: u32, height: u32) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba8.extend_from_slice(&[
                (x * 255 / (width - 1)) as u8,
                (y * 255 / (height - 1)) as u8,
                96,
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

/// Colour noise, every texel its own hue: what BC1's four colours a block cannot hold.
fn noisy(width: u32, height: u32) -> ImageData {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    };
    let mut rgba8 = Vec::new();
    for _ in 0..width * height {
        rgba8.extend_from_slice(&[next(), next(), next(), 255]);
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// A grey mask, one value in every channel.
fn mask(width: u32, height: u32) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let v = ((x * 2 + y * 2) * 255 / (2 * (width + height - 2))) as u8;
            rgba8.extend_from_slice(&[v, v, v, 255]);
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

fn cook(image: &ImageData, usage: TextureUsage, processing: &TextureProcessing) -> CookedTexture {
    CookedTexture::cook_source(&SourceImage::from(image.clone()), usage, processing, true)
}

fn total_bytes(texture: &CookedTexture) -> usize {
    texture.levels.iter().map(Vec::len).sum()
}

#[test]
fn small_takes_bc4_for_a_red_only_map() {
    let image = mask(64, 64);
    let bc4 = cook(&image, MASK, &small());
    assert_eq!(bc4.encoding, TextureEncoding::Bc4);
    bc4.validate().unwrap();
    let bc7 = cook(&image, MASK, &TextureProcessing::default());
    assert_eq!(
        bc7.encoding,
        TextureEncoding::Bc7,
        "Auto is unchanged for masks"
    );
    assert_eq!(total_bytes(&bc4) * 2, total_bytes(&bc7), "half of BC7");
    // Read as a GPU samples it: red, then (0, 0, 1).
    let decoded = bc4.decode_level(0);
    for (texel, source) in decoded.rgba8.chunks(4).zip(image.rgba8.chunks(4)) {
        assert!(texel[0].abs_diff(source[0]) <= 4, "{texel:?} {source:?}");
        assert_eq!(texel[1..], [0, 0, 255]);
    }
    // A map that is also read in green and blue is not red-only: it is an opaque data map,
    // which BC1 holds here.
    let shared = cook(&image, MASK.merge(DATA), &small());
    assert_eq!(shared.encoding, TextureEncoding::Bc1);
}

#[test]
fn small_takes_bc1_only_where_it_holds_the_picture() {
    let smooth = smooth(64, 64);
    assert!(bc1_psnr(&smooth) >= BC1_MIN_PSNR, "{}", bc1_psnr(&smooth));
    let bc1 = cook(&smooth, COLOR, &small());
    assert_eq!(bc1.encoding, TextureEncoding::Bc1);
    bc1.validate().unwrap();
    let bc7 = cook(&smooth, COLOR, &TextureProcessing::default());
    assert_eq!(total_bytes(&bc1) * 2, total_bytes(&bc7));
    // Opaque in, opaque out: no block falls into BC1's punch-through mode.
    for level in 0..bc1.levels.len() {
        assert!(bc1.decode_level(level).rgba8.chunks(4).all(|t| t[3] == 255));
    }
    // Within tolerance of the BC7 cook's: the levels a close view sees at 32 dB, and the
    // next at 25. Below that this picture is a gradient in two directions inside every
    // block, which BC1's one line of colours cannot follow; a texture's real small levels
    // are averages, and smoother.
    for level in 0..3 {
        let psnr = bc1.level_psnr(&bc7, level);
        let floor = if level < 2 { 32.0 } else { 25.0 };
        assert!(psnr >= floor, "level {level}: {psnr:.1} dB");
    }

    let noisy = noisy(64, 64);
    assert!(bc1_psnr(&noisy) < BC1_MIN_PSNR);
    assert_eq!(cook(&noisy, COLOR, &small()).encoding, TextureEncoding::Bc7);
    // A data map passes the same way; a normal map stays BC5, and a cut-out keeps BC7.
    assert_eq!(cook(&smooth, DATA, &small()).encoding, TextureEncoding::Bc1);
    assert_eq!(
        cook(&smooth, NORMAL, &small()).encoding,
        TextureEncoding::Bc5
    );
    let mut cut_out = smooth.clone();
    cut_out.rgba8[3] = 0;
    assert_eq!(
        cook(&cut_out, COLOR, &small()).encoding,
        TextureEncoding::Bc7
    );
}

#[test]
fn asked_for_formats_and_sizes_that_are_not_blocks() {
    let image = smooth(64, 32);
    let asked = |compression| TextureProcessing {
        compression,
        ..Default::default()
    };
    let bc1 = cook(&image, COLOR, &asked(TextureCompression::Bc1));
    assert_eq!(bc1.encoding, TextureEncoding::Bc1);
    assert_eq!(bc1.levels[0].len(), 64 * 32 / 2, "half a byte a texel");
    let bc4 = cook(&image, DATA, &asked(TextureCompression::Bc4));
    assert_eq!(bc4.encoding, TextureEncoding::Bc4);
    assert_eq!(bc4.levels[0].len(), 64 * 32 / 2);
    // Not whole blocks: the plain form, as for every other block format.
    let odd = smooth(30, 30);
    assert_eq!(
        cook(&odd, COLOR, &asked(TextureCompression::Bc1)).encoding,
        TextureEncoding::Rgba8
    );
    assert_eq!(cook(&odd, COLOR, &small()).encoding, TextureEncoding::Rgba8);
    // A smaller limit drops whole levels and then settles on the level it starts at.
    let limited = cook(
        &smooth(256, 256),
        COLOR,
        &TextureProcessing {
            max_size: Some(64),
            ..small()
        },
    );
    assert_eq!(
        (limited.width, limited.encoding),
        (64, TextureEncoding::Bc1)
    );
}

#[test]
fn the_new_encodings_round_trip_and_are_deterministic() {
    for (image, usage) in [(smooth(64, 64), COLOR), (mask(32, 32), MASK)] {
        let first = cook(&image, usage, &small());
        let second = cook(&image, usage, &small());
        assert_eq!(first, second, "the same bytes every time");
        let bytes = cooked::encode_texture(&first);
        assert_eq!(cooked::decode_texture(&bytes).unwrap(), first);
        // A tier with a smaller limit decodes a top level that is not whole blocks.
        let limited = first.limited_to(2);
        assert_eq!(limited.encoding, TextureEncoding::Rgba8);
        limited.validate().unwrap();
    }
}

#[test]
fn defaults_are_unchanged() {
    // `Auto` with every usage gives the encodings it always did, and `Small` is opt-in.
    let image = smooth(64, 64);
    for (usage, encoding) in [
        (COLOR, TextureEncoding::Bc7),
        (DATA, TextureEncoding::Bc7),
        (MASK, TextureEncoding::Bc7),
        (NORMAL, TextureEncoding::Bc5),
    ] {
        let auto = cook(&image, usage, &TextureProcessing::default());
        assert_eq!(auto.encoding, encoding);
    }
    assert_eq!(
        cook(&image, MASK, &TextureProcessing::default()),
        cook(&image, DATA, &TextureProcessing::default()),
        "a mask cooks as data did"
    );
    assert_eq!(
        CookedTexture::cook(&image, COLOR, true),
        cook(&image, COLOR, &TextureProcessing::default())
    );
    let _ = (ColorSpace::Srgb, MipFilter::Box);
}

// 75b: better mips.

fn kaiser() -> TextureProcessing {
    TextureProcessing {
        mip_filter: MipFilter::Kaiser,
        ..Default::default()
    }
}

/// The halving NVIDIA's tools call Kaiser, written out the long way: every texel of the
/// smaller level from the source in two dimensions at once, in f64 with the library's sine.
fn reference_halving(image: &ImageData) -> Vec<[f64; 4]> {
    let i0 = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x * x / 4.0) / f64::from(k * k);
            sum += term;
        }
        sum
    };
    let weight = |offset: f64| {
        let x = offset / 2.0;
        let sinc = (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x);
        let r = x / 3.0;
        sinc * i0(4.0 * (1.0 - r * r).max(0.0).sqrt()) / i0(4.0)
    };
    let taps: Vec<f64> = (0..12).map(|t| weight(t as f64 - 5.5)).collect();
    let total: f64 = taps.iter().sum();
    let (w, h) = (image.width / 2, image.height / 2);
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f64; 4];
            for (ty, wy) in taps.iter().enumerate() {
                for (tx, wx) in taps.iter().enumerate() {
                    let sx = (2 * x as i64 + tx as i64 - 5).clamp(0, image.width as i64 - 1);
                    let sy = (2 * y as i64 + ty as i64 - 5).clamp(0, image.height as i64 - 1);
                    let texel = image.pixel(sx as u32, sy as u32);
                    for c in 0..4 {
                        sum[c] += wx * wy / (total * total) * f64::from(texel[c]) / 255.0;
                    }
                }
            }
            out.push(sum);
        }
    }
    out
}

#[test]
fn kaiser_mips_match_the_reference_and_are_sharper_than_the_box() {
    // A stripe pattern of period 8 across, data so the comparison is in stored values.
    let (width, height) = (64u32, 16u32);
    let mut rgba8 = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let v = 128.0 + 100.0 * (std::f64::consts::TAU * f64::from(x) / 8.0).sin();
            rgba8.extend_from_slice(&[v.round() as u8, (y * 16) as u8, 77, 255]);
        }
    }
    let image = ImageData {
        width,
        height,
        rgba8,
    };
    let chain = image.mip_chain_options(
        ColorSpace::Linear,
        &ackee_asset::mips::MipOptions {
            filter: MipFilter::Kaiser,
            ..Default::default()
        },
    );
    assert_eq!(chain[0], image, "the top level is the source");
    let reference = reference_halving(&image);
    for (texel, expected) in chain[1].rgba8.chunks(4).zip(&reference) {
        for c in 0..4 {
            let expected = (expected[c].clamp(0.0, 1.0) * 255.0).round();
            assert!(
                (f64::from(texel[c]) - expected).abs() <= 1.0,
                "{texel:?} {expected}"
            );
        }
    }
    // The box keeps less of the stripes' contrast than the Kaiser filter does.
    let contrast = |level: &ImageData| {
        let row: Vec<f64> = level
            .rgba8
            .chunks(4)
            .take(level.width as usize)
            .map(|t| f64::from(t[0]))
            .collect();
        row.iter().cloned().fold(f64::MIN, f64::max) - row.iter().cloned().fold(f64::MAX, f64::min)
    };
    let boxed = image.mip_chain(ColorSpace::Linear);
    assert!(
        contrast(&chain[1]) > contrast(&boxed[1]) + 8.0,
        "{} {}",
        contrast(&chain[1]),
        contrast(&boxed[1])
    );
    // The same sizes as the box chain, odd sizes included, and the same bytes every time.
    let odd = smooth(37, 12);
    let sizes = |chain: &[ImageData]| {
        chain
            .iter()
            .map(|l| (l.width, l.height))
            .collect::<Vec<_>>()
    };
    let kaiser_odd = odd.mip_chain_with(ColorSpace::Srgb, MipFilter::Kaiser);
    assert_eq!(sizes(&kaiser_odd), sizes(&odd.mip_chain(ColorSpace::Srgb)));
    assert_eq!(
        kaiser_odd,
        odd.mip_chain_with(ColorSpace::Srgb, MipFilter::Kaiser)
    );
}

/// A bumpy normal map: unit vectors leaning every way, encoded 0 to 255.
fn bumpy_normals(size: u32) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let a = f64::from(x) * 1.7 + f64::from(y) * 0.9;
            let (nx, ny) = (0.6 * a.sin(), 0.6 * (a * 1.3).cos());
            let nz = (1.0 - nx * nx - ny * ny).sqrt();
            let enc = |v: f64| ((v + 1.0) * 0.5 * 255.0).round() as u8;
            rgba8.extend_from_slice(&[enc(nx), enc(ny), enc(nz), 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

#[test]
fn normal_maps_are_renormalised_at_every_level() {
    let image = bumpy_normals(64);
    let length = |texel: &[u8]| {
        let n: Vec<f64> = texel[..3]
            .iter()
            .map(|&v| f64::from(v) / 255.0 * 2.0 - 1.0)
            .collect();
        (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
    };
    let uncompressed = |processing: TextureProcessing| TextureProcessing {
        compression: TextureCompression::Uncompressed,
        ..processing
    };
    let renormalised = cook(&image, NORMAL, &uncompressed(kaiser()));
    let boxed = cook(&image, NORMAL, &uncompressed(TextureProcessing::default()));
    let shortest = |texture: &CookedTexture, level: usize| {
        texture
            .decode_level(level)
            .rgba8
            .chunks(4)
            .map(length)
            .fold(f64::MAX, f64::min)
    };
    for level in 1..renormalised.levels.len() {
        let shortest = shortest(&renormalised, level);
        assert!(shortest > 0.98, "level {level}: {shortest}");
    }
    // The box's vectors shrink where the bumps average out.
    assert!(shortest(&boxed, 3) < 0.9, "{}", shortest(&boxed, 3));
    // As BC5 (the normal map's own encoding) the cook still renormalises before encoding.
    let bc5 = cook(&image, NORMAL, &kaiser());
    assert_eq!(bc5.encoding, TextureEncoding::Bc5);
}

/// Leaves: soft-edged blobs of alpha over about a third of the texture, as a leaf card's
/// painted alpha has, from random values on a coarse grid blended between.
fn leaves(size: u32) -> ImageData {
    const CELL: u32 = 4;
    let cells = size / CELL + 2;
    let mut state = 0x9e37_79b9u32;
    let grid: Vec<f32> = (0..cells * cells)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 1000) as f32 / 1000.0
        })
        .collect();
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let (gx, gy) = (x as f32 / CELL as f32, y as f32 / CELL as f32);
            let (ix, iy) = (gx as u32, gy as u32);
            let (fx, fy) = (gx - ix as f32, gy - iy as f32);
            let at = |cx: u32, cy: u32| grid[(cy * cells + cx) as usize];
            let top = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
            let bottom = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
            let v = top * (1.0 - fy) + bottom * fy;
            let alpha = ((v - 0.6) * 5.0 + 0.5).clamp(0.0, 1.0);
            rgba8.extend_from_slice(&[40, 120, 30, (alpha * 255.0).round() as u8]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

#[test]
fn foliage_keeps_its_density_at_distance() {
    let image = leaves(128);
    let coverage_of = |level: &ImageData| {
        level.rgba8.chunks(4).filter(|t| t[3] >= 128).count() as f64
            / (level.rgba8.len() / 4) as f64
    };
    let top = coverage_of(&image);
    assert!((0.15..0.45).contains(&top), "{top}");
    let uncompressed = TextureProcessing {
        compression: TextureCompression::Uncompressed,
        ..Default::default()
    };
    let thinned = cook(&image, COLOR, &uncompressed);
    let kept = cook(
        &image,
        COLOR,
        &TextureProcessing {
            alpha_coverage: Some(0.5),
            ..uncompressed
        },
    );
    // Levels down to 16×16 (256 texels, so a texel is 0.4% of the level).
    for level in 1..=3 {
        let kept = coverage_of(&kept.decode_level(level));
        assert!(
            (kept - top).abs() < 0.03,
            "level {level}: {kept} against {top}"
        );
    }
    // Without it the averaged alpha falls under the cutoff and the tree thins out.
    assert!(coverage_of(&thinned.decode_level(3)) < top * 0.8);
    // With a box filter the colour is the box's (in floating point, so within a step of the
    // integer filter's): only alpha is scaled.
    for (a, b) in kept
        .decode_level(2)
        .rgba8
        .chunks(4)
        .zip(thinned.decode_level(2).rgba8.chunks(4))
    {
        assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 1), "{a:?} {b:?}");
    }
}
