//! What laying out text costs on the CPU (Phase 70): `cargo run -p ackee_render
//! --example text_layout_bench` (the dev profile is optimized).
//!
//! Times, each as the mean of many runs: a Latin paragraph wrapped at a width (UAX #14 and the
//! greedy fit), the same unwrapped (no line breaking at all, as a label is), a Japanese
//! paragraph, a Thai paragraph (its words found by dictionary), a menu frame's vertices (the
//! five-language menus of the reference images, built on the CPU as the renderer builds them),
//! and one glyph's multi-channel distance field.

use std::time::Instant;

use ackee_render::testing::{every_script, script_fonts};
use ackee_render::text::{TextStyle, layout, layout_styled};

fn time(label: &str, runs: u32, mut f: impl FnMut()) {
    f();
    let start = Instant::now();
    for _ in 0..runs {
        f();
    }
    let each = start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
    println!("{label:<52} {each:>9.4} ms");
}

fn main() -> Result<(), String> {
    let latin = "The fog rolls in off the marsh at dusk. Hold the line at the old mill until \
                 the lanterns are lit, then fall back to the chapel and wait for the bell. \
                 Nobody goes out alone after dark.";
    let fonts = script_fonts("ja")?;
    time(
        "Latin paragraph, 196 characters, wrapped at 400",
        2000,
        || {
            std::hint::black_box(layout(&fonts, 0, 20.0, latin, 400.0));
        },
    );
    time("Latin paragraph, unwrapped", 2000, || {
        std::hint::black_box(layout(&fonts, 0, 20.0, latin, 0.0));
    });
    let japanese = every_script("menu.ja.hint")?.repeat(4);
    time("Japanese paragraph, 104 characters, wrapped", 2000, || {
        std::hint::black_box(layout(&fonts, 0, 20.0, &japanese, 400.0));
    });
    let thai_fonts = script_fonts("th")?;
    let thai = every_script("sample.thai")?.repeat(3);
    time(
        "Thai paragraph, 120 characters, wrapped (dictionary)",
        500,
        || {
            std::hint::black_box(layout(&thai_fonts, 0, 20.0, &thai, 400.0));
        },
    );
    let style = TextStyle {
        max_lines: 2,
        ellipsis: true,
        letter_spacing: 1.0,
        ..Default::default()
    };
    time(
        "Latin paragraph, styled: 2 lines and an ellipsis",
        2000,
        || {
            std::hint::black_box(layout_styled(&fonts, 0, 20.0, latin, 400.0, &style));
        },
    );
    for locale in ["ja", "ar", "hi"] {
        let fonts = script_fonts(locale)?;
        let mut canvas = ackee_scene::ui::UiCanvas::default();
        for part in ["title", "items", "hint"] {
            let text = every_script(&format!("menu.{locale}.{part}"))?;
            for line in text.split('|') {
                canvas.text_box(
                    [100.0, 100.0],
                    40.0,
                    [1.0; 4],
                    ackee_scene::ui::TextAlign::Left,
                    0,
                    900.0,
                    line,
                );
            }
        }
        let mut atlas = ackee_render::ui::GlyphAtlas::default();
        time(
            &format!("menu frame's vertices, {locale} (6 text draws)"),
            500,
            || {
                let mesh = ackee_render::ui::UiBuilder {
                    fonts: &fonts,
                    atlas: &mut atlas,
                    size: (1920, 1080),
                }
                .build(&canvas, |_| true);
                std::hint::black_box(mesh);
            },
        );
    }
    let hack = ackee_render::text::DEFAULT_FONT_BYTES;
    let face = rustybuzz::ttf_parser::Face::parse(hack, 0).map_err(|e| e.to_string())?;
    let glyph = face.glyph_index('g').ok_or("no g")?.0;
    time(
        "one glyph's distance field (Hack 'g', 48 texels/em)",
        50,
        || {
            std::hint::black_box(ackee_render::msdf::glyph_field(hack, glyph));
        },
    );
    Ok(())
}
