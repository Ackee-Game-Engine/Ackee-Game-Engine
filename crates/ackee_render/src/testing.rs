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
/// and right-to-left text shaped and reordered (59d).
pub const UI_REFERENCE_CASES: [&str; 11] = [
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
];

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
