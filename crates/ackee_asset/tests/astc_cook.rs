//! Phase 100A11: the cook writes ASTC for phones and tablets where it writes BC for the
//! desktop. Each kind of texture decodes back within its error budget, the cook's bytes are
//! the same every run, the pack format carries them, and a desktop cook is what it was.

use std::path::Path;

use ackee_asset::{
    BC1_MIN_PSNR, CookedTexture, ImageData, SourceImage, TextureCompression, TextureEncoding,
    TextureProcessing, TextureTarget, TextureUsage, cooked, load_image,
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
const MASK: TextureUsage = TextureUsage {
    color: false,
    normal: false,
    data: false,
    sprite: false,
    mask: true,
};

fn sample(name: &str) -> ImageData {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/seasons_assets")
        .join(name);
    load_image(&path).unwrap()
}

fn small() -> TextureProcessing {
    TextureProcessing {
        compression: TextureCompression::Small,
        ..Default::default()
    }
}

/// The decoded top level against the same texture uncompressed, in dB over the channels a
/// kind of texture is read in.
fn psnr(cooked: &CookedTexture, image: &ImageData, channels: usize) -> f64 {
    let decoded = cooked.decode_level(0);
    let (mut sum, mut count) = (0.0f64, 0usize);
    for (a, b) in decoded
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(image.rgba8.as_chunks::<4>().0)
    {
        for c in 0..channels {
            let d = (f64::from(a[c]) - f64::from(b[c])) / 255.0;
            sum += d * d;
            count += 1;
        }
    }
    10.0 * (count as f64 / sum.max(1e-12)).log10()
}

#[test]
fn each_kind_of_texture_cooks_to_astc_within_its_budget() {
    // (texture, use, settings, the encoding it gets, the channels read, the budget in dB)
    let cases: [(
        &str,
        TextureUsage,
        TextureProcessing,
        TextureEncoding,
        usize,
        f64,
    ); 4] = [
        // Colour: ASTC 4×4 is BC7's size, and should come near its quality.
        (
            "Isla_head_base_colour.png",
            COLOR,
            TextureProcessing::default(),
            TextureEncoding::Astc4x4,
            3,
            38.0,
        ),
        // A normal map is read in red and green. BC5 holds this one at 37 dB; ASTC's second
        // weight plane gives green weights of its own, about 34 (ADR 0134).
        (
            "Isla_head_normal.png",
            NORMAL,
            TextureProcessing::default(),
            TextureEncoding::Astc4x4,
            2,
            33.0,
        ),
        // The smallest format for an occlusion map: 8×8 only where it holds the texture to
        // BC1's floor. This face's ambient occlusion has fine creases 8×8 blurs (28 dB), so
        // it keeps 4×4; a smooth map keeps 8×8 (below).
        (
            "Isla_head_occlusion.png",
            MASK,
            small(),
            TextureEncoding::Astc4x4,
            1,
            BC1_MIN_PSNR,
        ),
        // And for a colour map: this face is too detailed for 8×8, so it keeps 4×4.
        (
            "Isla_head_base_colour.png",
            COLOR,
            small(),
            TextureEncoding::Astc4x4,
            3,
            38.0,
        ),
    ];
    for (name, usage, processing, expected, channels, budget) in cases {
        let image = sample(name);
        let source = SourceImage::from(image.clone());
        let cooked = CookedTexture::cook_source(&source, usage, &processing, TextureTarget::Astc);
        cooked.validate().unwrap();
        let measured = psnr(&cooked, &image, channels);
        eprintln!(
            "{name} as {}: {measured:.1} dB (budget {budget})",
            cooked.encoding.label()
        );
        assert_eq!(cooked.encoding, expected, "{name}");
        assert!(measured >= budget, "{name}: {measured:.1} dB < {budget}");
        // The smaller levels are whole ASTC too, down to 1×1.
        assert_eq!(
            cooked.levels.len(),
            ackee_asset::mip_level_count(image.width, image.height) as usize
        );
    }
}

#[test]
fn a_smooth_map_asked_to_be_smallest_keeps_eight_by_eight() {
    // A broad, soft occlusion falloff, as a baked AO map of a large plain surface is.
    let (w, h) = (128u32, 128u32);
    let mut rgba8 = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - 64.0, y as f32 - 64.0);
            let v = (255.0 - (dx * dx + dy * dy).sqrt() * 2.2).clamp(40.0, 255.0) as u8;
            rgba8.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let image = ImageData {
        width: w,
        height: h,
        rgba8,
    };
    let cooked = CookedTexture::cook_source(
        &SourceImage::from(image.clone()),
        MASK,
        &small(),
        TextureTarget::Astc,
    );
    assert_eq!(cooked.encoding, TextureEncoding::Astc8x8);
    assert_eq!(cooked.levels[0].len(), 16 * 16 * 16, "2 bits a texel");
    assert!(psnr(&cooked, &image, 1) >= BC1_MIN_PSNR);
}

#[test]
fn the_astc_cook_is_the_same_every_run_and_survives_the_pack_format() {
    let image = sample("Isla_head_normal.png");
    let a = CookedTexture::cook(&image, NORMAL, TextureTarget::Astc);
    let b = CookedTexture::cook(&image, NORMAL, TextureTarget::Astc);
    assert_eq!(a, b, "the same bytes every run");
    assert_eq!(
        cooked::decode_texture(&cooked::encode_texture(&a)).unwrap(),
        a
    );
}

#[test]
fn a_desktop_cook_is_unchanged_and_hdr_stays_half_floats_on_phones() {
    let image = sample("Isla_head_normal.png");
    assert_eq!(
        CookedTexture::cook(&image, NORMAL, true),
        CookedTexture::cook(&image, NORMAL, TextureTarget::Bc)
    );
    assert_eq!(
        CookedTexture::cook(&image, NORMAL, true).encoding,
        TextureEncoding::Bc5
    );
    let sky = CookedTexture::cook_float(8, 8, vec![[2.0, 1.0, 0.5, 1.0]; 64], TextureTarget::Astc);
    assert_eq!(sky.encoding, TextureEncoding::Rgba16f);
    assert_eq!(
        CookedTexture::cook_float(8, 8, vec![[2.0, 1.0, 0.5, 1.0]; 64], true).encoding,
        TextureEncoding::Bc6h
    );
}

#[test]
fn eight_by_eight_needs_whole_eight_texel_blocks() {
    assert_eq!(
        TextureTarget::Astc.apply(TextureEncoding::Bc4, 64, 32),
        TextureEncoding::Astc8x8
    );
    assert_eq!(
        TextureTarget::Astc.apply(TextureEncoding::Bc4, 64, 36),
        TextureEncoding::Astc4x4
    );
    assert_eq!(
        TextureTarget::Bc.apply(TextureEncoding::Bc4, 64, 36),
        TextureEncoding::Bc4
    );
}
