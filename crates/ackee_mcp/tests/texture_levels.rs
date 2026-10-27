//! `assets.texture_levels` (Phase 75f): a texture cooked as the cook would, its block format
//! and every mip level, following the texture's settings file.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

/// A smooth 64 × 32 picture as a PNG.
fn picture() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(64, 32, |x, y| {
        image::Rgba([(x * 4) as u8, (y * 8) as u8, 96, 255])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

#[test]
fn levels_follow_the_cook_and_the_settings() {
    let (dir, _session, mut harness) = harness("texture-levels");
    let textures = dir.join("assets/textures");
    std::fs::create_dir_all(&textures).unwrap();
    std::fs::write(textures.join("wall.png"), picture()).unwrap();

    let result = harness.call(
        "assets.texture_levels",
        json!({ "path": "textures/wall.png" }),
    );
    let levels = ok(&result);
    assert_eq!(levels["encoding"], "BC7");
    assert_eq!(
        (levels["width"].as_u64(), levels["height"].as_u64()),
        (Some(64), Some(32))
    );
    let list = levels["levels"].as_array().unwrap();
    assert_eq!(list.len(), 7, "64 x 32 down to 1 x 1");
    assert_eq!(list[0]["bytes"], 64 * 32, "a byte a texel");
    assert_eq!(
        (list[6]["width"].as_u64(), list[6]["height"].as_u64()),
        (Some(1), Some(1))
    );
    let psnr = levels["psnr"].as_f64().expect("BC7 is not exact on a ramp");
    assert!(psnr > 35.0, "{psnr}");

    // The smallest format asked for: BC1 holds this ramp, at half the bytes.
    std::fs::write(
        textures.join("wall.png.texture.ron"),
        "(compression: Small)",
    )
    .unwrap();
    let result = harness.call(
        "assets.texture_levels",
        json!({ "path": "textures/wall.png" }),
    );
    let small = ok(&result);
    assert_eq!(small["encoding"], "BC1");
    assert_eq!(small["levels"][0]["bytes"], 64 * 32 / 2);
    assert!(small["bytes"].as_u64() < levels["bytes"].as_u64());

    // A smaller side to cook from drops the top levels, as a size limit does.
    let result = harness.call(
        "assets.texture_levels",
        json!({ "path": "textures/wall.png", "max_size": 16 }),
    );
    let limited = ok(&result);
    assert_eq!(limited["width"], 16);
    assert_eq!(limited["levels"].as_array().unwrap().len(), 5);

    let message = failed(&harness.call(
        "assets.texture_levels",
        json!({ "path": "textures/missing.png" }),
    ));
    assert!(!message.is_empty());
}
