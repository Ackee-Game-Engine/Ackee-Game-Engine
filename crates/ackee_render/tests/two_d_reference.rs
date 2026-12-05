//! 2D lights against their reference images on both tiers (Phase 58c), and a 2D scene with no
//! lights drawn exactly as before 58c.
//!
//! The references are `tests/reference/two_d/<case>_<tier>.png`, written by
//! `cargo run -p ackee_render --example two_d_reference`. `unlit` was drawn by the renderer as
//! it was before 2D lights went per pixel, and must be matched exactly: a scene without 2D
//! lights takes the same path, vertex for vertex. Metal on Apple silicon rounds about one pixel
//! in twenty of it a level apart from the GPU the references were drawn on, so there it is held
//! to within one level everywhere instead (Phase 100A2). The lit cases may differ by a level
//! here and there between GPUs, which the comparison allows, and the two tiers are held to one
//! another.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_render::testing::{
    TWO_D_REFERENCE_CASES, TWO_D_REFERENCE_SIZE, draw_2d_reference, two_d_reference_dir,
    ui_images_match,
};
use ackee_render::{RenderError, Renderer, Tier};

fn headless_renderer() -> Option<Renderer> {
    let (width, height) = TWO_D_REFERENCE_SIZE;
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Full => "full",
        Tier::Downlevel => "downlevel",
    }
}

#[test]
fn two_d_cases_match_their_references_on_both_tiers() {
    let Some(probe) = headless_renderer() else {
        return;
    };
    let tiers: &[Tier] = if probe.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    drop(probe);
    let output = std::env::var_os("ACKEE_TEST_OUTPUT").map(std::path::PathBuf::from);
    let mut drawn_by_tier = Vec::new();
    for &tier in tiers {
        let mut renderer = headless_renderer().expect("found once already");
        renderer.set_tier(tier).unwrap();
        let metal = renderer.info().backend == "Metal";
        let mut drawn = Vec::new();
        for case in TWO_D_REFERENCE_CASES {
            let image = draw_2d_reference(&mut renderer, case).unwrap();
            let path = two_d_reference_dir().join(format!("{case}_{}.png", tier_name(tier)));
            let reference = ackee_asset::load_image(&path).unwrap_or_else(|e| {
                panic!(
                    "{}: {e}; run `cargo run -p ackee_render --example two_d_reference`",
                    path.display()
                )
            });
            if let Some(dir) = &output {
                image
                    .save_png(dir.join(format!("two_d_{case}_{}.png", tier_name(tier))))
                    .unwrap();
            }
            match case {
                // No 2D lights: exactly what was drawn before.
                "unlit" if metal => {
                    if let Err(difference) = ui_images_match(&image, &reference, 1, 0.0) {
                        panic!("unlit on {tier:?} is not what it was, to a level: {difference}");
                    }
                }
                "unlit" => assert!(
                    image.rgba8 == reference.rgba8,
                    "unlit on {tier:?} is not what it was: {:?}",
                    ui_images_match(&image, &reference, 0, 0.0)
                ),
                _ => {
                    if let Err(difference) = ui_images_match(&image, &reference, 4, 0.002) {
                        panic!("{case} on {tier:?} differs from its reference: {difference}");
                    }
                }
            }
            drawn.push(image);
        }
        drawn_by_tier.push(drawn);
    }
    // The tiers draw the lit cases alike: the same shader on both.
    if let [full, downlevel] = drawn_by_tier.as_slice() {
        for ((case, a), b) in TWO_D_REFERENCE_CASES.iter().zip(full).zip(downlevel) {
            if let Err(difference) = ui_images_match(a, b, 4, 0.002) {
                panic!("{case} differs between the tiers: {difference}");
            }
        }
    }
}

/// What the lit cases show: light and shadow where they should be, and a normal map's bumps.
#[test]
fn lights_shadow_softly_and_normal_maps_shade() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let unlit = draw_2d_reference(&mut renderer, "unlit").unwrap();
    let lit = draw_2d_reference(&mut renderer, "lit").unwrap();
    let luma = |image: &ackee_asset::ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
    };
    // A wall stands right of the light: in front of it is lit, behind it is in shadow.
    let (lx, ly) = ackee_render::testing::TWO_D_LIGHT_PIXEL;
    let (front, behind) = (luma(&lit, lx + 20, ly), luma(&lit, lx + 90, ly));
    assert!(front > behind + 60, "lit {front}, shadowed {behind}");
    // The shadow's upper edge crosses this column near y = 2.1 (row 48): it is soft, the
    // light changing across it over several rows rather than in one step.
    let edge: Vec<i64> = (0..24)
        .map(|dy| i64::from(luma(&lit, lx + 90, ly - 40 + dy)))
        .collect();
    let total = edge.iter().max().unwrap() - edge.iter().min().unwrap();
    let step = edge.windows(2).map(|w| (w[0] - w[1]).abs()).max().unwrap();
    assert!(total > 60 && step * 3 < total, "{edge:?}");
    assert_ne!(unlit.rgba8, lit.rgba8);
    // A normal-mapped sprite lit from its left is brighter on its bumps' left sides.
    let bumps = draw_2d_reference(&mut renderer, "normal_mapped").unwrap();
    let (bx, by) = ackee_render::testing::TWO_D_BUMP_PIXEL;
    let (left, right) = (luma(&bumps, bx - 3, by), luma(&bumps, bx + 3, by));
    assert!(left > right + 20, "left {left}, right {right}");
}
