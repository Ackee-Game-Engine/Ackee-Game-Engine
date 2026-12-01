//! Highlights (ADR 0153): an outline round an entity and what is under it, where it is seen
//! and where something stands in front of it.
//!
//! A green block stands in front of the camera, and in half the cases a grey wall stands
//! between them. The block's silhouette is a square on screen, measured from a frame without
//! the wall; a highlight's line is the red pixels just outside that square, and its fill the
//! red ones inside it. No curve, no bloom and a fixed exposure of 1, so a pixel of the line is
//! the colour asked for.
//!
//! On both tiers. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, Exposure, Highlight, HighlightMode, MaterialDesc,
    MaterialTemplate, MeshRenderer, PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{propagate_transforms, set_parent};

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 160;
const TIERS: [Tier; 2] = [Tier::Full, Tier::Downlevel];

fn post() -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        anti_aliasing: AntiAliasing::None,
        ..Default::default()
    }
}

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    renderer_of(tier, SIZE, SIZE)
}

fn renderer_of(tier: Tier, width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            renderer.set_post_settings(post());
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    // Twice: the first frame of a new set of passes builds them.
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The camera, a dim sun, a green block at the origin and, where `wall`, a grey wall between
/// the block and the camera, wide enough to hide all of it. Returns the block.
fn stage(renderer: &mut Renderer, world: &mut World, wall: bool) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 7.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -0.4, -1.0), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.6));
    // Unlit, so every pixel of the block is the one green and its square can be measured.
    let green = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.0, 0.7, 0.0, 1.0],
        ..Default::default()
    });
    let block = world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: cube,
            material: green,
        },
    ));
    if wall {
        let slab = renderer.upload_mesh(&MeshData::cube(1.0));
        let grey = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: [0.25, 0.25, 0.25, 1.0],
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 2.5).with_scale(Vec3::new(5.0, 5.0, 0.2)),
            MeshRenderer {
                mesh: slab,
                material: grey,
            },
        ));
    }
    block
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 170 && p[1] < 90 && p[2] < 90
}

fn is_green(p: [u8; 4]) -> bool {
    p[1] > 120 && p[0] < 60 && p[2] < 60
}

/// The square the block covers on screen, from a frame without a wall: `(x0, y0, x1, y1)`,
/// the last two one past the end.
fn block_square(image: &ImageData) -> (u32, u32, u32, u32) {
    let mut square = (SIZE, SIZE, 0, 0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            if is_green(image.pixel(x, y)) {
                square = (
                    square.0.min(x),
                    square.1.min(y),
                    square.2.max(x + 1),
                    square.3.max(y + 1),
                );
            }
        }
    }
    assert!(square.2 > square.0 + 20, "the block is in the frame");
    square
}

/// The red pixels outside the square (a line) and inside it (a fill), and whether any red
/// pixel is further from the square than `reach` pixels.
fn reds(image: &ImageData, square: (u32, u32, u32, u32), reach: u32) -> (usize, usize, bool) {
    let (x0, y0, x1, y1) = square;
    let (mut line, mut fill, mut stray) = (0, 0, false);
    for y in 0..SIZE {
        for x in 0..SIZE {
            if !is_red(image.pixel(x, y)) {
                continue;
            }
            let inside = (x0..x1).contains(&x) && (y0..y1).contains(&y);
            if inside {
                fill += 1;
                continue;
            }
            line += 1;
            let near = x + reach >= x0 && x < x1 + reach && y + reach >= y0 && y < y1 + reach;
            stray |= !near;
        }
    }
    (line, fill, stray)
}

fn red(width: f32, mode: HighlightMode, fill: f32) -> Highlight {
    Highlight {
        color: [1.0, 0.0, 0.0, 1.0],
        width,
        mode,
        fill,
    }
}

/// A highlight lines the block where it is seen, and through the wall where it is hidden;
/// each mode keeps the part it is for; and with none the frame is the one it was.
#[test]
fn a_highlight_lines_what_is_seen_and_what_is_hidden() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        // 3 pixels at 1080 lines is under one at 160: a line asked for is at least a pixel.
        // 20 is three pixels here.
        let width = 20.0f32.min(ackee_render::highlight::MAX_HIGHLIGHT_WIDTH);
        let pixels = (width * SIZE as f32 / 1080.0).max(1.0);
        let reach = pixels.ceil() as u32 + 1;
        for wall in [false, true] {
            let mut world = World::new();
            let block = stage(&mut renderer, &mut world, wall);
            let plain = render(&mut renderer, &world);
            let square = {
                let mut open = World::new();
                stage(&mut renderer, &mut open, false);
                block_square(&render(&mut renderer, &open))
            };
            let side = (square.2 - square.0) as usize;
            assert_eq!(reds(&plain, square, reach).0, 0, "{tier:?}: nothing is red");
            for mode in [
                HighlightMode::Always,
                HighlightMode::Visible,
                HighlightMode::Hidden,
            ] {
                let _ = world.insert(block, red(width, mode, 0.0));
                let image = render(&mut renderer, &world);
                let (line, fill, stray) = reds(&image, square, reach);
                let shown = match mode {
                    HighlightMode::Always => true,
                    HighlightMode::Visible => !wall,
                    HighlightMode::Hidden => wall,
                };
                assert!(
                    !stray,
                    "{tier:?}, wall {wall}, {mode:?}: a line near its block"
                );
                assert_eq!(
                    fill, 0,
                    "{tier:?}, wall {wall}, {mode:?}: no fill asked for"
                );
                match shown {
                    // At least a pixel's ring round the square, and no more than the width's.
                    true => assert!(
                        line >= 4 * side
                            && line <= 4 * (side + 2 * reach as usize) * reach as usize,
                        "{tier:?}, wall {wall}, {mode:?}: a line round the block ({line} \
                         pixels round a square {side} a side)"
                    ),
                    false => assert_eq!(
                        line, 0,
                        "{tier:?}, wall {wall}, {mode:?}: this mode shows nothing here"
                    ),
                }
                // The block itself is drawn as it was: where it is seen it is still green.
                if !wall {
                    let (cx, cy) = ((square.0 + square.2) / 2, (square.1 + square.3) / 2);
                    assert!(
                        is_green(image.pixel(cx, cy)),
                        "{tier:?}: the block is itself"
                    );
                }
            }
            // Taken away again (a default one says none), the frame is the first one.
            let _ = world.insert(block, Highlight::NONE);
            let after = render(&mut renderer, &world);
            assert!(
                after.rgba8 == plain.rgba8,
                "{tier:?}, wall {wall}: with no highlight the frame is what it was"
            );
        }
    }
}

/// A fill ghosts the hidden block through the wall, and leaves a seen one alone.
#[test]
fn a_fill_shows_what_is_hidden_and_nothing_that_is_seen() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        for wall in [false, true] {
            let mut world = World::new();
            let block = stage(&mut renderer, &mut world, wall);
            let square = {
                let mut open = World::new();
                stage(&mut renderer, &mut open, false);
                block_square(&render(&mut renderer, &open))
            };
            let area = ((square.2 - square.0) * (square.3 - square.1)) as usize;
            // No line, a whole fill: red over the grey wall is red.
            let _ = world.insert(block, red(0.0, HighlightMode::Always, 1.0));
            let (line, fill, _) = reds(&render(&mut renderer, &world), square, 2);
            assert_eq!(line, 0, "{tier:?}, wall {wall}: no line asked for");
            match wall {
                true => assert!(
                    fill * 10 >= area * 9,
                    "{tier:?}: the hidden block is filled ({fill} of {area} pixels)"
                ),
                false => assert_eq!(fill, 0, "{tier:?}: a block in plain sight is not"),
            }
        }
    }
}

/// A highlight on a parent lines its children's meshes, and a child with a default one of its
/// own is left out.
#[test]
fn a_highlight_reaches_what_is_under_it() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        let block = stage(&mut renderer, &mut world, true);
        let square = {
            let mut open = World::new();
            stage(&mut renderer, &mut open, false);
            block_square(&render(&mut renderer, &open))
        };
        let group =
            world.spawn_bundle((Transform::default(), red(20.0, HighlightMode::Always, 0.0)));
        set_parent(&mut world, block, Some(group), false).unwrap();
        propagate_transforms(&mut world);
        let (line, ..) = reds(&render(&mut renderer, &world), square, 5);
        assert!(
            line > 100,
            "{tier:?}: the parent's highlight lines the child ({line})"
        );
        let _ = world.insert(block, Highlight::NONE);
        let (line, ..) = reds(&render(&mut renderer, &world), square, 5);
        assert_eq!(line, 0, "{tier:?}: a child that says none has none");
    }
}

/// A thin line is drawn beside a wide one. Every line used to be looked for at quarters of
/// the widest width on screen, so a look under a quarter as wide was never found. At 1080
/// lines, where a width is that many pixels: a block lined at 1.5 has the same red pixels with
/// another block lined at 8 above it as it has alone.
#[test]
fn a_thin_line_is_drawn_beside_a_wide_one() {
    let _guard = gpu_lock();
    const TALL: (u32, u32) = (480, 1080);
    let count = |image: &ImageData, test: fn([u8; 4]) -> bool| {
        (0..TALL.1)
            .flat_map(|y| (0..TALL.0).map(move |x| (x, y)))
            .filter(|&(x, y)| test(image.pixel(x, y)))
            .count()
    };
    fn is_blue(p: [u8; 4]) -> bool {
        p[2] > 170 && p[0] < 90 && p[1] < 90
    }
    for tier in TIERS {
        let Some(mut renderer) = renderer_of(tier, TALL.0, TALL.1) else {
            continue;
        };
        let mut world = World::new();
        let block = stage(&mut renderer, &mut world, false);
        let cube = renderer.upload_mesh(&MeshData::cube(1.0));
        let grey = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: [0.25, 0.25, 0.25, 1.0],
            ..Default::default()
        });
        // Above the block, well clear of it: the two lines never meet.
        let other = world.spawn_bundle((
            Transform::from_xyz(0.0, 2.4, 0.0),
            MeshRenderer {
                mesh: cube,
                material: grey,
            },
        ));
        let _ = world.insert(block, red(1.5, HighlightMode::Always, 0.0));
        let alone = count(&render(&mut renderer, &world), is_red);
        assert!(alone > 400, "{tier:?}: the thin line alone ({alone})");
        let _ = world.insert(
            other,
            Highlight {
                color: [0.0, 0.0, 1.0, 1.0],
                width: 8.0,
                mode: HighlightMode::Always,
                fill: 0.0,
            },
        );
        let both = render(&mut renderer, &world);
        assert!(
            count(&both, is_blue) > alone,
            "{tier:?}: the wide line is there"
        );
        assert_eq!(
            count(&both, is_red),
            alone,
            "{tier:?}: and the thin one is what it was alone"
        );
    }
}

/// Under the temporal filter the line is still there, and still where the block is, frame
/// after frame.
#[test]
fn a_temporal_filter_keeps_the_line() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        anti_aliasing: AntiAliasing::Taa,
        ..post()
    });
    let mut world = World::new();
    let block = stage(&mut renderer, &mut world, true);
    let square = {
        let mut open = World::new();
        stage(&mut renderer, &mut open, false);
        for _ in 0..8 {
            renderer.render_world(&open).unwrap();
        }
        block_square(&renderer.read_pixels().unwrap())
    };
    let _ = world.insert(block, red(20.0, HighlightMode::Always, 0.0));
    let mut counts = Vec::new();
    for frame in 0..16 {
        renderer.render_world(&world).unwrap();
        if frame >= 8 {
            let (line, _, stray) = reds(&renderer.read_pixels().unwrap(), square, 6);
            assert!(!stray, "frame {frame}: the line stays by its block");
            counts.push(line);
        }
    }
    let (least, most) = (*counts.iter().min().unwrap(), *counts.iter().max().unwrap());
    assert!(least > 100, "the line is there every frame: {counts:?}");
    assert!(most * 3 < least * 4, "and holds still: {counts:?}");
}
