//! Every UI draw against its reference image, on both tiers (Phase 59a), and right-to-left
//! text shaped and reordered against its own (59d).
//!
//! The references are `tests/reference/ui/<case>.png`, written by
//! `cargo run -p ackee_render --example ui_reference`. The draws add no shader, so the tiers
//! draw the same triangles and match the same image; a few edge texels may round differently
//! between GPUs, which the comparison allows.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_render::testing::{
    UI_REFERENCE_CASES, UI_REFERENCE_SIZE, draw_ui_reference, ui_images_match, ui_reference_dir,
};
use ackee_render::{RenderError, Renderer, Tier};

fn headless_renderer() -> Option<Renderer> {
    let (width, height) = UI_REFERENCE_SIZE;
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

#[test]
fn every_ui_draw_matches_its_reference_on_both_tiers() {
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
    for &tier in tiers {
        let mut renderer = headless_renderer().expect("found once already");
        renderer.set_tier(tier).unwrap();
        for case in UI_REFERENCE_CASES {
            let drawn = draw_ui_reference(&mut renderer, case).unwrap();
            let path = ui_reference_dir().join(format!("{case}.png"));
            let reference = ackee_asset::load_image(&path).unwrap_or_else(|e| {
                panic!(
                    "{}: {e}; run `cargo run -p ackee_render --example ui_reference`",
                    path.display()
                )
            });
            if let Some(dir) = &output {
                drawn
                    .save_png(dir.join(format!("ui_{case}_{tier:?}.png")))
                    .unwrap();
            }
            if let Err(difference) = ui_images_match(&drawn, &reference, 8, 0.002) {
                panic!("{case} on {tier:?} differs from its reference: {difference}");
            }
        }
    }
}

/// The reference images show what they say: the Hebrew is drawn right to left (its first
/// letter rightmost), and the Arabic joins, so it draws fewer glyphs than it has letters.
#[test]
fn right_to_left_text_is_reordered_and_shaped() {
    use ackee_render::text::{Face, UiFonts, layout};
    let mut fonts = UiFonts::default();
    let face = Face::from_bytes("AckeeRtlTest.ttf", ackee_render::testing::RTL_TEST_FONT).unwrap();
    let font = fonts.add("AckeeRtlTest.ttf", face);
    // "AB", then alef, bet, gimel and dalet, then "123", in a left-to-right line. By the
    // bidirectional algorithm the number after the Hebrew belongs to its run: the run is drawn
    // right to left, the number keeping its own order, so "123" comes first and alef last.
    let line = &layout(
        &fonts,
        font,
        100.0,
        "AB \u{5D0}\u{5D1}\u{5D2}\u{5D3} 123",
        0.0,
    )[0];
    let characters: String = line.glyphs.iter().map(|g| g.character).collect();
    assert_eq!(characters, "AB 123 \u{5D3}\u{5D2}\u{5D1}\u{5D0}");
    assert!(line.glyphs.iter().all(|g| g.shaped.is_some()));
    // beh, lam, alef: beh initial, then lam-alef in one glyph.
    let arabic = &layout(&fonts, font, 100.0, "\u{628}\u{644}\u{627}", 0.0)[0];
    assert_eq!(arabic.glyphs.len(), 2, "{:?}", arabic.glyphs);
    // A line with nothing to shape is laid out as it always was.
    let latin = &layout(&fonts, 0, 100.0, "AB 123", 0.0)[0];
    assert!(latin.glyphs.iter().all(|g| g.shaped.is_none()));
}

/// Phase 70b: every character of the five menus and the script samples is drawn from its
/// locale's font, which has it, and the shaper finds a glyph for each; Devanagari and Bengali
/// make conjuncts (fewer glyphs than characters), and Thai wraps between dictionary words.
#[test]
fn every_script_is_drawn_from_its_locales_font_and_shaped() {
    use ackee_render::testing::{every_script, script_fonts};
    use ackee_render::text::{break_opportunities, layout};
    for locale in ["ja", "zh-Hans", "ko", "ar", "hi"] {
        let fonts = script_fonts(locale).unwrap();
        for part in ["title", "items", "hint"] {
            let text = every_script(&format!("menu.{locale}.{part}")).unwrap();
            for line in layout(&fonts, 0, 44.0, &text.replace('|', " "), 920.0) {
                for glyph in &line.glyphs {
                    if let Some(shaped) = glyph.shaped {
                        assert_ne!(shaped.glyph, 0, "{locale} {part}: {glyph:?}");
                    } else {
                        let face = fonts.face(glyph.face).unwrap();
                        assert!(face.has(glyph.character), "{locale} {part}: {glyph:?}");
                    }
                }
            }
        }
    }
    for (locale, sample) in [("hi", "devanagari"), ("bn", "bengali")] {
        let fonts = script_fonts(locale).unwrap();
        let text = every_script(&format!("sample.{sample}")).unwrap();
        let line = &layout(&fonts, 0, 100.0, &text, 0.0)[0];
        assert!(
            line.glyphs.len() < text.chars().count(),
            "{sample}: {} glyphs for {} characters",
            line.glyphs.len(),
            text.chars().count()
        );
    }
    let fonts = script_fonts("th").unwrap();
    let thai = every_script("sample.thai").unwrap();
    let lines = layout(&fonts, 0, 110.0, &thai, 900.0);
    assert!(lines.len() > 1, "the Thai paragraph wraps");
    // Each line after the first starts where the dictionary found a word's end.
    let breaks: Vec<usize> = break_opportunities(&thai).iter().map(|b| b.0).collect();
    for line in &lines[1..] {
        let at = line.source.start;
        assert!(
            breaks.contains(&at),
            "a line starts at byte {at}, not a word's start"
        );
    }
}
