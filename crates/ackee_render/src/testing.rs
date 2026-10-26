//! What the renderer declares, countable without a device.
//!
//! The forward pass's bind group layouts are built against a hard per-tier limit, and the one
//! that bites -- sixteen sampled textures a fragment stage on a WebGL2-class device -- cannot
//! be checked on the machines the tests run on: the renderer raises the limit to whatever the
//! adapter offers, and every desktop GPU offers far more. So the lists are built here as data
//! and counted, which is a check that runs everywhere.
//!
//! See `crates/ackee_render/tests/binding_budget.rs`.

/// One of the forward pass's bind group layouts, at one tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Group 0: the lights, the shadows, the environment and the sky.
    Frame { full: bool },
    /// Group 1: the material's own maps.
    Material { full: bool },
    /// Group 3 for a mesh morphing in the vertex shader: the palette, the eight (slot, weight)
    /// pairs and the delta texture. The only texture the forward pass's *vertex* stage has
    /// ever bound, which is a limit of its own and one nothing was counting.
    Morph { full: bool, skinned: bool },
}

/// The Downlevel tier's frame group, which is the one with a limit worth counting against.
pub const FRAME_GROUP: Group = Group::Frame { full: false };
/// The Downlevel tier's material group.
pub const MATERIAL_GROUP: Group = Group::Material { full: false };
/// The Full tier's, for comparison.
pub const FULL_FRAME_GROUP: Group = Group::Frame { full: true };
/// The Full tier's material group.
pub const FULL_MATERIAL_GROUP: Group = Group::Material { full: true };
/// The Downlevel tier's morph group, for a draw that is skinned as well as morphing, which is
/// the widest of the four.
pub const MORPH_GROUP: Group = Group::Morph {
    full: false,
    skinned: true,
};

fn entries(group: Group) -> Vec<wgpu::BindGroupLayoutEntry> {
    match group {
        // Ray queries and mesh shaders add to the Full tier only, and neither is a thing a
        // Downlevel device has, so the count below is the tier's floor either way.
        Group::Frame { full } => crate::clustered::gpu::frame_layout_entries(full, false, false),
        Group::Material { full } => crate::renderer::material_layout_entries(full, full),
        Group::Morph { full, skinned } => crate::morphs::morph_layout_entries(full, skinned),
    }
}

fn textures_in(group: Group, stage: wgpu::ShaderStages) -> u32 {
    entries(group)
        .iter()
        .filter(|entry| matches!(entry.ty, wgpu::BindingType::Texture { .. }))
        .filter(|entry| entry.visibility.contains(stage))
        .count() as u32
}

/// How many sampled textures a group declares in the fragment stage.
///
/// The limit is per stage, so this is counted per stage: samplers, uniform buffers and storage
/// buffers have limits of their own and are not what this counts;
/// `max_sampled_textures_per_shader_stage` is the one the forward pass is closest to.
pub fn sampled_textures(group: Group) -> u32 {
    textures_in(group, wgpu::ShaderStages::FRAGMENT)
}

/// The same for the vertex stage, which has a budget of its own and until the blendshape
/// vertex path had nothing in it at all.
pub fn vertex_sampled_textures(group: Group) -> u32 {
    textures_in(group, wgpu::ShaderStages::VERTEX)
}

/// Mean structural similarity of two frames' luminance over 8×8 windows: the measure the
/// repository uses between tiers (the villa's Downlevel frame against its Full one) and between
/// backends (Phase 28a), where byte parity is not promised. 1 is identical.
///
/// # Panics
///
/// When the frames differ in size.
pub fn ssim(a: &ackee_asset::ImageData, b: &ackee_asset::ImageData) -> f64 {
    assert_eq!(
        (a.width, a.height),
        (b.width, b.height),
        "the frames are the same size"
    );
    let luma = |image: &ackee_asset::ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0u32;
    for wy in (0..a.height.saturating_sub(8)).step_by(8) {
        for wx in (0..a.width.saturating_sub(8)).step_by(8) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += luma(a, x, y);
                    mb += luma(b, x, y);
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let (da, db) = (luma(a, x, y) - ma, luma(b, x, y) - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            let (va, vb, cov) = (va / 63.0, vb / 63.0, cov / 63.0);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    if windows == 0 {
        return 1.0;
    }
    total / f64::from(windows)
}

/// The mean absolute difference between two frames, in 8-bit levels per colour channel (alpha
/// left out), as `tests/meshlets_d3d12.rs` measures D3D12 against Vulkan.
///
/// # Panics
///
/// When the frames differ in size.
pub fn mean_error(a: &ackee_asset::ImageData, b: &ackee_asset::ImageData) -> f64 {
    assert_eq!(a.rgba8.len(), b.rgba8.len(), "the frames are the same size");
    let pixels = a.rgba8.len() / 4;
    if pixels == 0 {
        return 0.0;
    }
    let total: u64 = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .map(|(x, y)| {
            x[..3]
                .iter()
                .zip(&y[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    total as f64 / (pixels * 3) as f64
}

// ----- The UI's reference images (Phase 59a and 59d) ----------------------------------------

/// The size the UI's reference images are drawn at: a quarter of 720p.
pub const UI_REFERENCE_SIZE: (u32, u32) = (320, 180);

/// The test font the right-to-left references draw with (`tests/fonts/AckeeRtlTest.ttf`, made
/// by `tests/fonts/make_rtl_test_font.py`): Hebrew letters and Arabic letters with joining
/// forms and a lam-alef ligature, as plain shapes.
pub const RTL_TEST_FONT: &[u8] = include_bytes!("../tests/fonts/AckeeRtlTest.ttf");

/// The UI reference cases, each drawn alone on a canvas: every draw of Phase 59a, Hack text,
/// right-to-left text shaped and reordered (59d), and Phase 70's: Devanagari, Bengali and Thai
/// (wrapped by dictionary), Han characters in each CJK locale's font, and a game's main menu in
/// Japanese, Simplified Chinese, Korean, Arabic and Hindi (70b and the *Done when*), and
/// styled text on the coverage atlas and from distance fields (70c).
pub const UI_REFERENCE_CASES: [&str; 23] = [
    "rounded_rect",
    "border",
    "linear_gradient",
    "radial_gradient",
    "nine_slice",
    "turned_quad",
    "clipped",
    "hack_text",
    "rich_text",
    "rtl_hebrew",
    "rtl_arabic",
    "devanagari",
    "bengali",
    "thai",
    "han_by_locale",
    "menu_ja",
    "menu_zh_hans",
    "menu_ko",
    "menu_ar",
    "menu_hi",
    "styled_text",
    "field_text",
    "field_effects",
];

/// The Noto subsets Phase 70's references draw with (`tests/fonts/make_script_subsets.py`,
/// SIL OFL 1.1), by the locale whose text they draw: read from the source tree when asked for,
/// so no build carries them.
pub const SCRIPT_FONTS: [(&str, &str); 8] = [
    ("ja", "NotoSansJP-subset.otf"),
    ("zh-Hans", "NotoSansSC-menus-subset.otf"),
    ("zh-Hant", "NotoSansTC-subset.otf"),
    ("ko", "NotoSansKR-subset.otf"),
    ("hi", "NotoSansDevanagari-subset.ttf"),
    ("bn", "NotoSansBengali-subset.ttf"),
    ("th", "NotoSansThai-subset.ttf"),
    ("ar", "NotoSansArabic-subset.ttf"),
];

/// A line of `tests/text/every_script.txt` by its key (`menu.ja.title`, `sample.thai`): the
/// text Phase 70's references draw.
pub fn every_script(key: &str) -> Result<String, String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/text/every_script.txt");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let (name, value) = line.split_once(" = ")?;
            (name == key).then(|| value.to_owned())
        })
        .ok_or_else(|| format!("no `{key}` in {}", path.display()))
}

/// The UI's fonts with [`SCRIPT_FONTS`] loaded as each locale's fonts (Phase 70b), and the
/// run in `locale`. Hack stays the font text asks for, so Latin is drawn as it always was.
pub fn script_fonts(locale: &str) -> Result<crate::text::UiFonts, String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
    let mut fonts = crate::text::UiFonts::default();
    for (key, file) in SCRIPT_FONTS {
        let bytes = std::fs::read(dir.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let id = fonts.add(file, crate::text::Face::from_bytes(file, &bytes)?);
        fonts.set_locale_font_ids(key, &[id]);
    }
    fonts.set_locale(locale);
    Ok(fonts)
}

/// A main menu in `locale`'s strings (`menu.<locale>.*`): a panel, a title, four buttons and a
/// hint wrapped to the panel, aligned to the right for a right-to-left language.
fn draw_menu(canvas: &mut ackee_scene::ui::UiCanvas, locale: &str) -> Result<(), String> {
    use ackee_scene::ui::TextAlign;
    let text = |part: &str| every_script(&format!("menu.{locale}.{part}"));
    let white = [1.0, 1.0, 1.0, 1.0];
    let rtl = locale == "ar";
    canvas.rounded_rect([140.0, 20.0, 1000.0, 680.0], 24.0, [0.12, 0.14, 0.18, 1.0]);
    canvas.text_box(
        [640.0, 40.0],
        72.0,
        white,
        TextAlign::Center,
        0,
        0.0,
        &text("title")?,
    );
    for (i, item) in text("items")?.split('|').enumerate() {
        let y = 150.0 + i as f32 * 100.0;
        let lit = i == 0;
        canvas.rounded_rect(
            [340.0, y, 600.0, 84.0],
            12.0,
            if lit {
                [0.1, 0.32, 0.42, 1.0]
            } else {
                [0.1, 0.13, 0.16, 1.0]
            },
        );
        canvas.text_box(
            [640.0, y + 14.0],
            52.0,
            white,
            TextAlign::Center,
            0,
            0.0,
            item,
        );
    }
    let (x, align) = if rtl {
        (1100.0, TextAlign::Right)
    } else {
        (180.0, TextAlign::Left)
    };
    canvas.text_box(
        [x, 560.0],
        44.0,
        [0.8, 0.85, 0.9, 1.0],
        align,
        0,
        920.0,
        &text("hint")?,
    );
    Ok(())
}

/// Where the reference images are kept.
pub fn ui_reference_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/ui")
}

/// A 12 x 12 frame for the nine-slice: a red border four texels wide round a white middle.
fn nine_slice_image() -> ackee_asset::ImageData {
    let mut rgba8 = Vec::with_capacity(12 * 12 * 4);
    for y in 0..12 {
        for x in 0..12 {
            let edge = !(4..8).contains(&x) || !(4..8).contains(&y);
            rgba8.extend(if edge {
                [200, 40, 40, 255]
            } else {
                [240, 240, 240, 255]
            });
        }
    }
    ackee_asset::ImageData {
        width: 12,
        height: 12,
        rgba8,
    }
}

/// Draws one reference case on `renderer` (made at [`UI_REFERENCE_SIZE`]) and reads it back.
pub fn draw_ui_reference(
    renderer: &mut crate::Renderer,
    case: &str,
) -> Result<ackee_asset::ImageData, String> {
    use ackee_scene::ui::{TextAlign, UiCanvas};
    let mut world = ackee_ecs::World::new();
    let mut canvas = UiCanvas::default();
    let mut fonts = crate::text::UiFonts::default();
    let white = [1.0, 1.0, 1.0, 1.0];
    let (gold, teal) = ([0.95, 0.75, 0.2, 1.0], [0.1, 0.6, 0.7, 1.0]);
    canvas.rect([0.0, 0.0, 1280.0, 720.0], [0.08, 0.08, 0.1, 1.0]);
    match case {
        "rounded_rect" => canvas.rounded_rect([240.0, 160.0, 800.0, 400.0], 120.0, gold),
        "border" => canvas.border([240.0, 160.0, 800.0, 400.0], 40.0, 80.0, teal),
        "linear_gradient" => {
            canvas.linear_gradient([160.0, 120.0, 960.0, 480.0], 30.0, gold, teal);
        }
        "radial_gradient" => {
            canvas.radial_gradient([340.0, 60.0, 600.0, 600.0], white, [0.2, 0.1, 0.4, 1.0]);
        }
        "nine_slice" => {
            let handle = renderer.upload_texture(&nine_slice_image());
            let mut textures = crate::ui::UiTextures::default();
            textures.0.insert("frame.png".to_owned(), handle);
            world.insert_resource(textures);
            canvas.nine_slice(
                [200.0, 120.0, 880.0, 480.0],
                white,
                "frame.png",
                [4.0, 4.0, 4.0, 4.0],
                [60.0, 60.0, 60.0, 60.0],
            );
        }
        "turned_quad" => canvas.quad([640.0, 360.0], [600.0, 240.0], 0.5, teal, None),
        "clipped" => {
            canvas.set_clip(Some([300.0, 200.0, 500.0, 300.0]));
            canvas.rounded_rect([240.0, 160.0, 800.0, 400.0], 120.0, gold);
            canvas.set_clip(None);
        }
        "hack_text" => canvas.text(
            [640.0, 300.0],
            96.0,
            white,
            TextAlign::Center,
            "Hack 0123 ~!",
        ),
        "rich_text" => canvas.rich_text(
            [100.0, 280.0],
            80.0,
            white,
            TextAlign::Left,
            0,
            0,
            "Press [color=#f0c040]A[/color] to [size=110]jump[/size]",
        ),
        "devanagari" | "bengali" | "thai" => {
            fonts = script_fonts(match case {
                "devanagari" => "hi",
                "bengali" => "bn",
                _ => "th",
            })?;
            // Thai wraps where the dictionary finds its words, the others between theirs.
            let width = if case == "thai" { 900.0 } else { 1160.0 };
            canvas.text_box(
                [60.0, 180.0],
                if case == "thai" { 110.0 } else { 100.0 },
                white,
                TextAlign::Left,
                0,
                width,
                &every_script(&format!("sample.{case}"))?,
            );
        }
        "han_by_locale" => {
            // The same characters in each locale's font: a Japanese, a Simplified Chinese, a
            // Traditional Chinese and a Korean row (the fonts' ids follow `SCRIPT_FONTS`).
            let han = every_script("sample.han")?;
            fonts = script_fonts("ja")?;
            for (row, (locale, _)) in SCRIPT_FONTS[..4].iter().enumerate() {
                let face = row as u32 + 1;
                let y = 20.0 + row as f32 * 170.0;
                canvas.text([40.0, y + 30.0], 96.0, gold, TextAlign::Left, *locale);
                canvas.text_box([480.0, y], 150.0, white, TextAlign::Left, face, 0.0, &han);
            }
        }
        "menu_ja" | "menu_zh_hans" | "menu_ko" | "menu_ar" | "menu_hi" => {
            let locale = match case {
                "menu_ja" => "ja",
                "menu_zh_hans" => "zh-Hans",
                "menu_ko" => "ko",
                "menu_ar" => "ar",
                _ => "hi",
            };
            fonts = script_fonts(locale)?;
            draw_menu(&mut canvas, locale)?;
        }
        "styled_text" => {
            // The coverage atlas with a style: spaced letters, a justified paragraph cut to
            // three lines with an ellipsis, an outline and a hard shadow.
            use ackee_scene::ui::TextStyle;
            canvas.styled_text(
                [60.0, 40.0],
                72.0,
                white,
                TextAlign::Left,
                0,
                0.0,
                "SPACED",
                TextStyle {
                    letter_spacing: 24.0,
                    outline_width: 4.0,
                    outline_color: [0.1, 0.1, 0.4, 1.0],
                    shadow_offset: [8.0, 8.0],
                    shadow_color: [0.0, 0.0, 0.0, 0.8],
                    ..Default::default()
                },
            );
            canvas.styled_text(
                [60.0, 200.0],
                64.0,
                gold,
                TextAlign::Left,
                0,
                1160.0,
                "Justified text stretches every line but the last to the width, and \
                 this one is cut short after three lines with an ellipsis at its end.",
                TextStyle {
                    justify: true,
                    line_height: 1.5,
                    max_lines: 3,
                    ellipsis: true,
                    ..Default::default()
                },
            );
        }
        "field_text" | "field_effects" => {
            // Distance fields: small text drawn very large stays sharp; with effects, a thick
            // outline and a soft shadow.
            use ackee_scene::ui::TextStyle;
            let effects = case == "field_effects";
            let style = TextStyle {
                distance_field: true,
                outline_width: if effects { 10.0 } else { 0.0 },
                outline_color: [0.1, 0.2, 0.6, 1.0],
                shadow_offset: if effects { [14.0, 14.0] } else { [0.0, 0.0] },
                shadow_softness: 10.0,
                shadow_color: if effects {
                    [0.0, 0.0, 0.0, 0.85]
                } else {
                    [0.0; 4]
                },
                ..Default::default()
            };
            canvas.styled_text(
                [60.0, 20.0],
                400.0,
                white,
                TextAlign::Left,
                0,
                0.0,
                "Ag",
                style,
            );
            canvas.styled_text(
                [700.0, 160.0],
                160.0,
                gold,
                TextAlign::Left,
                0,
                0.0,
                "R&W",
                style,
            );
            canvas.styled_text(
                [60.0, 560.0],
                48.0,
                teal,
                TextAlign::Left,
                0,
                0.0,
                "Small text, sharp too.",
                style,
            );
        }
        "rtl_hebrew" | "rtl_arabic" => {
            let face = crate::text::Face::from_bytes("AckeeRtlTest.ttf", RTL_TEST_FONT)?;
            let font = fonts.add("AckeeRtlTest.ttf", face);
            // A right-to-left run inside a left-to-right line with numbers: the Hebrew is
            // reversed and the digits keep their order; the Arabic joins and makes lam-alef.
            let text = if case == "rtl_hebrew" {
                "AB \u{5D0}\u{5D1}\u{5D2}\u{5D3} 123"
            } else {
                "\u{628}\u{644}\u{627} \u{633}\u{645}\u{633} \u{628}\u{628}\u{628}"
            };
            canvas.text_box(
                [80.0, 240.0],
                120.0,
                white,
                TextAlign::Left,
                font,
                0.0,
                text,
            );
        }
        other => return Err(format!("no UI reference case `{other}`")),
    }
    world.insert_resource(canvas);
    world.insert_resource(fonts);
    renderer.render_world(&world).map_err(|e| e.to_string())?;
    renderer.read_pixels().map_err(|e| e.to_string())
}

/// How two renders of a case may differ and still match: no channel by more than `levels`, in
/// more than `share` of the pixels.
pub fn ui_images_match(
    a: &ackee_asset::ImageData,
    b: &ackee_asset::ImageData,
    levels: u8,
    share: f64,
) -> Result<(), String> {
    if (a.width, a.height) != (b.width, b.height) {
        return Err(format!(
            "{}x{} against {}x{}",
            a.width, a.height, b.width, b.height
        ));
    }
    let off = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .filter(|(p, q)| {
            p[..3]
                .iter()
                .zip(&q[..3])
                .any(|(x, y)| x.abs_diff(*y) > levels)
        })
        .count();
    let total = (a.width * a.height) as usize;
    if off as f64 > share * total as f64 {
        return Err(format!(
            "{off} of {total} pixels differ by more than {levels} levels (mean {:.3})",
            mean_error(a, b)
        ));
    }
    Ok(())
}

// ----- 2D reference images (Phase 58c and 58d) ---------------------------------------------

/// The size the 2D reference images are drawn at.
pub const TWO_D_REFERENCE_SIZE: (u32, u32) = (320, 180);

/// The 2D cases with reference images, each drawn on both tiers: sprites and a tilemap with
/// no 2D lights (drawn exactly as before Phase 58c's lights were per pixel), the same lit by
/// 2D lights with soft shadows, and a normal-mapped sprite and tiles lit from the side.
pub const TWO_D_REFERENCE_CASES: [&str; 3] = ["unlit", "lit", "normal_mapped"];

/// Where the 2D reference images are kept: `<case>_<tier>.png`.
pub fn two_d_reference_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/two_d")
}

/// A sheet of four 8 × 8 tiles in a row, each a two-colour checker of its own.
fn two_d_sheet() -> ackee_asset::ImageData {
    let colours: [([u8; 3], [u8; 3]); 4] = [
        ([200, 70, 60], [240, 190, 90]),
        ([60, 150, 80], [150, 220, 120]),
        ([70, 90, 190], [140, 190, 240]),
        ([170, 170, 170], [90, 90, 90]),
    ];
    let mut rgba8 = Vec::with_capacity(32 * 8 * 4);
    for y in 0..8u32 {
        for x in 0..32u32 {
            let (a, b) = colours[(x / 8) as usize];
            let c = if (x / 2 + y / 2) % 2 == 0 { a } else { b };
            rgba8.extend([c[0], c[1], c[2], 255]);
        }
    }
    ackee_asset::ImageData {
        width: 32,
        height: 8,
        rgba8,
    }
}

/// A normal map of round bumps, four by four on a 32 × 32 image, in the sheet's layout
/// (green up, as OpenGL's are).
pub fn two_d_bumps() -> ackee_asset::ImageData {
    let mut rgba8 = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            let (cx, cy) = ((x % 8) as f32 + 0.5 - 4.0, (y % 8) as f32 + 0.5 - 4.0);
            let r2 = (cx * cx + cy * cy) / 16.0;
            // A hemisphere: x right, y up (the image's rows run down).
            let (nx, ny) = if r2 < 1.0 {
                (cx / 4.0, -cy / 4.0)
            } else {
                (0.0, 0.0)
            };
            let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
            let byte = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
            rgba8.extend([byte(nx), byte(ny), byte(nz), 255]);
        }
    }
    ackee_asset::ImageData {
        width: 32,
        height: 32,
        rgba8,
    }
}

/// The sprites and tilemap every 2D case draws: a backdrop, a strip of tiles, and three
/// sprites (textured, turned, flipped and tinted, and solid), on a camera 9 units tall.
fn two_d_scene(world: &mut ackee_ecs::World, sheet: ackee_core::Handle<crate::GpuTexture>) {
    use crate::two_d::{TileChunkRender, TileLayerRender, TileQuad, TilemapRender};
    use crate::{Camera2d, Sprite};
    use ackee_scene::Transform;
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 10.0),
        Camera2d {
            height: 9.0,
            clear_color: [0.02, 0.02, 0.03, 1.0],
            active: true,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, -1.0),
        Sprite {
            color: [0.5, 0.5, 0.55, 1.0],
            size: [16.0, 9.0],
            layer: -10,
            ..Default::default()
        },
    ));
    let tile = |i: u32| [i as f32 / 4.0, 0.0, (i + 1) as f32 / 4.0, 1.0];
    let quads: Vec<TileQuad> = (0..16)
        .flat_map(|x| (0..2).map(move |y| (x, y)))
        .map(|(x, y)| TileQuad {
            min: [x as f32 - 8.0, y as f32 - 4.5],
            size: [1.0, 1.0],
            uv_rect: tile(((x + y) % 4) as u32),
        })
        .collect();
    world.spawn_bundle((
        Transform::default(),
        TilemapRender {
            layers: vec![TileLayerRender {
                texture: Some(sheet),
                normal_map: None,
                layer: 0,
                color: [1.0; 4],
                chunks: vec![TileChunkRender::new(quads)],
            }],
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(-4.0, 0.5, 0.0),
        Sprite {
            texture: Some(sheet),
            size: [4.0, 1.0],
            layer: 1,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform {
            translation: ackee_core::math::Vec3::new(1.0, 1.0, 0.0),
            rotation: ackee_core::math::Quat::from_rotation_z(0.5),
            ..Default::default()
        },
        Sprite {
            texture: Some(sheet),
            color: [1.0, 0.6, 0.6, 0.85],
            size: [2.0, 2.0],
            layer: 2,
            flip_x: true,
            uv_rect: tile(2),
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(5.0, -1.0, 0.0),
        Sprite {
            color: [0.9, 0.85, 0.3, 1.0],
            size: [1.5, 3.0],
            layer: 3,
            ..Default::default()
        },
    ));
}

/// Draws one 2D reference case on `renderer` (made at [`TWO_D_REFERENCE_SIZE`]) and reads it
/// back.
pub fn draw_2d_reference(
    renderer: &mut crate::Renderer,
    case: &str,
) -> Result<ackee_asset::ImageData, String> {
    renderer.set_post_settings(crate::post::PostSettings {
        tonemapping: false,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    use crate::two_d::{Ambient2d, Light2d, Occluder2d, TilemapRender};
    use ackee_scene::Transform;
    let mut world = ackee_ecs::World::new();
    let sheet = renderer.upload_texture(&two_d_sheet());
    two_d_scene(&mut world, sheet);
    match case {
        "unlit" => {}
        "lit" => {
            // A warm light left of a wall (a dark sprite and its outline), a cool one right,
            // and a light without shadows low down.
            world.insert_resource(Ambient2d([0.12, 0.12, 0.16]));
            let wall = ([-3.0f32, -0.5f32], [-2.5f32, 1.5f32]);
            world.spawn_bundle((
                Transform::from_xyz(-2.75, 0.5, 0.0),
                crate::Sprite {
                    color: [0.25, 0.22, 0.2, 1.0],
                    size: [0.5, 2.0],
                    layer: 4,
                    ..Default::default()
                },
            ));
            let (a, b) = wall;
            world.spawn_bundle((
                Transform::default(),
                Occluder2d {
                    segments: vec![
                        ([a[0], a[1]], [b[0], a[1]]),
                        ([b[0], a[1]], [b[0], b[1]]),
                        ([b[0], b[1]], [a[0], b[1]]),
                        ([a[0], b[1]], [a[0], a[1]]),
                    ],
                },
            ));
            let (lx, ly) = TWO_D_LIGHT_AT;
            world.spawn_bundle((
                Transform::from_xyz(lx, ly, 0.0),
                Light2d {
                    color: [1.0, 0.8, 0.55],
                    intensity: 1.6,
                    radius: 7.0,
                    ..Default::default()
                },
            ));
            world.spawn_bundle((
                Transform::from_xyz(5.5, 2.0, 0.0),
                Light2d {
                    color: [0.4, 0.6, 1.0],
                    intensity: 1.2,
                    radius: 4.0,
                    ..Default::default()
                },
            ));
            world.spawn_bundle((
                Transform::from_xyz(2.0, -3.5, 0.0),
                Light2d {
                    color: [0.6, 1.0, 0.6],
                    radius: 3.0,
                    shadows: false,
                    ..Default::default()
                },
            ));
        }
        "normal_mapped" => {
            // A white sprite of round bumps, and the tiles bumped too, lit from the left.
            let bumps = renderer.upload_texture_with(&two_d_bumps(), crate::TextureOptions::TABLE);
            world.insert_resource(Ambient2d([0.05, 0.05, 0.06]));
            world.spawn_bundle((
                Transform::from_xyz(2.0, 0.5, 0.0),
                crate::Sprite {
                    color: [0.9, 0.9, 0.9, 1.0],
                    size: [4.0, 4.0],
                    layer: 5,
                    normal_map: Some(bumps),
                    ..Default::default()
                },
            ));
            let maps: Vec<ackee_ecs::Entity> = world
                .query_ref::<(ackee_ecs::Entity, &TilemapRender)>()
                .map(|(e, _)| e)
                .collect();
            for map in maps {
                if let Some(render) = world.get_mut::<TilemapRender>(map) {
                    for layer in &mut render.layers {
                        layer.normal_map = Some(bumps);
                    }
                }
            }
            world.spawn_bundle((
                Transform::from_xyz(-3.0, 0.5, 0.0),
                Light2d {
                    radius: 10.0,
                    intensity: 2.0,
                    height: 1.0,
                    ..Default::default()
                },
            ));
        }
        other => return Err(format!("no 2D reference case `{other}`")),
    }
    renderer.render_world(&world).map_err(|e| e.to_string())?;
    renderer.read_pixels().map_err(|e| e.to_string())
}

/// Where the `lit` case's warm light is, in the world.
pub const TWO_D_LIGHT_AT: (f32, f32) = (-5.0, 1.0);

/// The warm light's pixel in the `lit` case (20 pixels a unit, the camera 16 × 9 units).
pub const TWO_D_LIGHT_PIXEL: (u32, u32) = (60, 70);

/// The centre of a bump of the `normal_mapped` case's sprite, in pixels.
pub const TWO_D_BUMP_PIXEL: (u32, u32) = (190, 70);
