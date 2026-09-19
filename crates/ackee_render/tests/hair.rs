//! Hair: the reader, the strands grown from a groom, the way they are shaded and shadowed, and
//! what they leave the rest of the frame looking like.
//!
//! The checks here are all about things a surface cannot do. A fibre is thinner than a pixel
//! and still has to be visible; its primary highlight is a band that moves *along* the strand
//! as the light tilts, which is the cuticle shift and nothing else; the far side of a head is
//! darker than the near one because the hair in between is in the way; and cards have to be the
//! same head as strands at the distance the two swap over.
//!
//! Frames are rendered without tonemapping or bloom, so the numbers are the shading's. Skips
//! (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`.

use std::sync::Arc;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, Exposure, GpuGroom, GroomData, HAIR_POINTS,
    HairCapsule, HairMaterial, HairPhysics, HairRenderer, HairRoot, HairSettings, MaterialDesc,
    MeshRenderer, PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared, and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 192;

fn headless(tier: Tier, size: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(size, size)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                ..Default::default()
            });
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
    renderer.render_world(world).expect("the frame renders");
    renderer.read_pixels().expect("the frame reads back")
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .expect("the frame is written");
    }
}

/// Mean structural similarity over 8x8 luminance windows, as the other tier comparisons
/// measure it (`tests/skin_and_eyes.rs`).
fn ssim(a: &ImageData, b: &ImageData) -> f64 {
    let luma = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0;
    for wy in (0..a.height - 8).step_by(8) {
        for wx in (0..a.width - 8).step_by(8) {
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
    total / f64::from(windows)
}

// ----- grooms -------------------------------------------------------------------------------

/// Where the content pack's grooms live, from this crate rather than from the working
/// directory, so the test runs wherever cargo puts it.
fn content() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/humans/hair")
}

/// A generated scalp: `rings` rings of strands over the top of a sphere of radius `radius`,
/// each strand hanging out and down, with `children` children per guide.
fn scalp(rings: u32, per_ring: u32, children: u32, radius: f32) -> GroomData {
    let mut groom = GroomData {
        name: "test scalp".into(),
        children,
        clump: 0.5,
        frizz: 0.15,
        root_width: 0.0006,
        tip_width: 0.0003,
        root_colour: [0.10, 0.055, 0.03],
        tip_colour: [0.26, 0.15, 0.08],
        ..Default::default()
    };
    for ring in 0..rings {
        // From the crown down to the ear line, which is where a scalp stops.
        let polar = 0.15 + (ring as f32 + 0.5) / rings as f32 * 1.15;
        for index in 0..per_ring {
            let azimuth = index as f32 / per_ring as f32 * std::f32::consts::TAU;
            let out = Vec3::new(
                polar.sin() * azimuth.cos(),
                polar.cos(),
                polar.sin() * azimuth.sin(),
            );
            groom.first_point.push(groom.positions.len() as u32);
            for k in 0..7 {
                let along = k as f32 / 6.0;
                // Out of the scalp, then curving down under its own weight.
                let point = out * (radius + along * 0.05) - Vec3::Y * (along * along * 0.07);
                groom.positions.push(point.to_array());
            }
        }
    }
    groom
}

/// A sphere, for the head the hair sits on.
fn sphere(radius: f32, segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    let rings = segments;
    for ring in 0..=rings {
        let polar = ring as f32 / rings as f32 * std::f32::consts::PI;
        for index in 0..=segments {
            let azimuth = index as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(
                polar.sin() * azimuth.cos(),
                polar.cos(),
                polar.sin() * azimuth.sin(),
            );
            mesh.positions.push((normal * radius).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs
                .push([index as f32 / segments as f32, ring as f32 / rings as f32]);
        }
    }
    let row = segments + 1;
    for ring in 0..rings {
        for index in 0..segments {
            let a = ring * row + index;
            mesh.indices
                .extend_from_slice(&[a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    mesh
}

// ----- the scene ----------------------------------------------------------------------------

/// A head with hair on it, lit by one directional light from `light`.
struct Scene {
    world: World,
    hair: Entity,
}

fn scene(renderer: &mut Renderer, groom: &GroomData, light: Vec3, with_hair: bool) -> Scene {
    let handle = renderer.upload_groom(groom);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.62).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            fov_y_radians: 40f32.to_radians(),
            near: 0.02,
            far: 8.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(light.normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.02, 0.02, 0.025],
            shadows: false,
            ..Default::default()
        },
    ));
    let mesh = renderer.upload_mesh(&sphere(0.1, 24));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.05, 0.05, 0.06, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    let hair = world.spawn_bundle((
        Transform::default(),
        HairRenderer {
            groom: handle,
            simulate: false,
            visible: with_hair,
            material: HairMaterial {
                // Well inside the strand half of the crossover at this distance.
                lod_cards: 1.0,
                lod_strands: 2.0,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    Scene { world, hair }
}

// ----- the reader ---------------------------------------------------------------------------

/// The renderer reads `.ackhair` itself rather than through `ackee_character`, and this is what
/// says the two agree: every groom the content pack ships decodes, with the counts its header
/// gives and strands that make sense.
#[test]
fn the_reader_decodes_every_groom_in_the_content_pack() {
    let directory = content();
    let mut read = 0;
    for entry in std::fs::read_dir(&directory).expect("the hair pack is there") {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_none_or(|suffix| suffix != "ackhair") {
            continue;
        }
        let bytes = std::fs::read(&path).expect("the groom reads");
        let name = path.file_stem().expect("a name").to_string_lossy();
        let groom = GroomData::named(&bytes, name.as_ref())
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(groom.name, name);
        assert!(groom.strand_count() > 0, "{}: no strands", path.display());
        assert!(
            groom.positions.len() >= groom.strand_count() * 2,
            "{}: strands of under two points",
            path.display(),
        );
        assert_eq!(
            bytes.len(),
            64 + 4 * groom.strand_count() + 12 * groom.positions.len()
        );
        assert!(groom.positions.iter().flatten().all(|v| v.is_finite()));
        // And it grows into something a GPU can hold: every strand the same length, children
        // inside their clump.
        let built = ackee_render::build_groom(&groom);
        assert_eq!(built.guides.len(), groom.strand_count() * HAIR_POINTS);
        assert_eq!(built.offsets.len(), built.strands.len() * HAIR_POINTS);
        assert!(built.strands.len() >= groom.strand_count());
        read += 1;
    }
    assert!(read >= 6, "the pack ships six grooms; {read} were read");
}

#[test]
fn truncated_and_garbled_grooms_are_refused_with_a_message() {
    let bytes = std::fs::read(content().join("brows.ackhair")).expect("the brows read");
    let message = |result: Result<GroomData, String>| result.unwrap_err();

    assert!(message(GroomData::decode(&bytes[..20])).contains("magic"));
    assert!(message(GroomData::decode(b"not a groom at all")).contains("magic"));
    assert!(message(GroomData::decode(&bytes[..bytes.len() - 4])).contains("bytes long"));
    let mut version = bytes.clone();
    version[8..12].copy_from_slice(&7u32.to_le_bytes());
    assert!(message(GroomData::decode(&version)).contains("version 7"));
    // Every byte of the header flipped: none of it may panic, and what survives must decode
    // into something whose strands are sound.
    for byte in 0..64 {
        let mut damaged = bytes.clone();
        damaged[byte] ^= 0xff;
        if let Ok(groom) = GroomData::decode(&damaged) {
            assert!(groom.positions.len() >= groom.strand_count());
            let built = ackee_render::build_groom(&groom);
            assert!(built.guides.iter().all(|point| point.is_finite()));
            assert!(built.spacing > 0.0);
        }
    }
}

// ----- child generation ---------------------------------------------------------------------

/// Children come from a hash of the indices, not from a random number generator, so two uploads
/// -- in two runs, on two machines -- grow exactly the same hair.
#[test]
fn two_uploads_of_one_groom_grow_the_same_children() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 32) else {
        return;
    };
    let groom = scalp(4, 24, 8, 0.1);
    let first = renderer.upload_groom(&groom);
    let second = renderer.upload_groom(&groom);
    assert_eq!(
        renderer.groom_child_offsets(first),
        renderer.groom_child_offsets(second),
    );
    assert_eq!(renderer.groom_guides(first), renderer.groom_guides(second));
    assert_eq!(renderer.groom_strands(first), Some((96, 96 * 9)));
    // And a groom is thrown away when nothing wants it.
    assert!(renderer.destroy_groom(second));
    assert!(renderer.groom(second).is_none());
    assert!(renderer.groom(first).is_some());
}

// ----- shading ------------------------------------------------------------------------------

/// The hair-covered half of the frame against the bare half, and where the brightest band of
/// hair sits down the strand.
struct Reading {
    /// The mean brightness of everything the groom covers.
    hair: f64,
    /// The mean brightness of the half of the frame away from the light.
    far_side: f64,
}

fn read(image: &ImageData, light_from_left: bool) -> Reading {
    let mut total = 0.0;
    let mut covered = 0.0f64;
    let mut far = (0.0f64, 0u32);
    for y in 0..image.height {
        for x in 0..image.width {
            let p = image.pixel(x, y);
            let luma = 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
            if luma <= 2.0 {
                continue;
            }
            total += luma;
            covered += 1.0;
            // The far side of the head from the light.
            let away = match light_from_left {
                true => x > image.width / 2,
                false => x < image.width / 2,
            };
            if away {
                far.0 += luma;
                far.1 += 1;
            }
        }
    }
    Reading {
        hair: total / covered.max(1.0),
        far_side: far.0 / f64::from(far.1.max(1)),
    }
}

/// Where down the frame the brightest tenth of the hair sits, 0 at the top.
///
/// The primary highlight is a band across the strands, and the only robust way to say where it
/// is on a head of curving fibres is the centroid of the brightest pixels: a brightest row
/// moves by one pixel at a time and a mean over everything is dominated by the bulk.
fn highlight_height(image: &ImageData) -> f64 {
    let luma = |x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let mut lit: Vec<(f64, u32)> = Vec::new();
    for y in 0..image.height {
        for x in 0..image.width {
            let value = luma(x, y);
            if value > 2.0 {
                lit.push((value, y));
            }
        }
    }
    assert!(
        lit.len() > 200,
        "the frame has hair in it: {} pixels",
        lit.len()
    );
    lit.sort_by(|a, b| b.0.total_cmp(&a.0));
    let take = (lit.len() / 10).max(16);
    let brightest = &lit[..take];
    let weight: f64 = brightest.iter().map(|(value, _)| value).sum();
    let height: f64 = brightest
        .iter()
        .map(|(value, y)| value * f64::from(*y))
        .sum();
    height / weight / f64::from(image.height)
}

/// A groom over a head, lit: it renders as hair (coloured, not grey), and the primary highlight
/// is a band that moves *along* the strand when the light tilts. That band is the R lobe, and
/// its shift with the cuticle tilt is the one thing a Kajiya-Kay highlight cannot do.
#[test]
fn a_lit_groom_renders_hair_with_a_highlight_that_moves_when_the_light_tilts() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let groom = scalp(6, 40, 12, 0.1);
    let high = scene(&mut renderer, &groom, Vec3::new(-0.3, -1.0, -0.55), true);
    let above = render(&mut renderer, &high.world);
    save(&above, "hair-light-above.png");
    let stats = renderer.stats().hair;
    assert_eq!(stats.grooms, 1);
    assert_eq!(stats.strands, 240 * 13, "guides and twelve children each");
    assert!(
        stats.compute,
        "the Full tier expands strands in a compute pass"
    );

    let reading = read(&above, true);
    assert!(reading.hair > 4.0, "the groom is lit: {}", reading.hair);
    let from_above = highlight_height(&above);
    // Hair, not a grey fibre: the red channel leads, because the colour is brown.
    let (mut red, mut blue, mut count) = (0.0f64, 0.0f64, 0u32);
    for y in 0..above.height {
        for x in 0..above.width {
            let p = above.pixel(x, y);
            if p[0] as u32 + p[1] as u32 + p[2] as u32 > 12 {
                red += f64::from(p[0]);
                blue += f64::from(p[2]);
                count += 1;
            }
        }
    }
    assert!(count > 200, "the groom covers the frame: {count} pixels");
    assert!(
        red > blue * 1.25,
        "hair is warm: {red} red against {blue} blue"
    );

    // The same head with the light coming from below rather than above: the band of primary
    // highlight slides along the strands, which is the cuticle shift and nothing else. A
    // Kajiya-Kay highlight would sit where the half vector puts it and go nowhere.
    let low = scene(&mut renderer, &groom, Vec3::new(-0.3, 0.75, -0.6), true);
    let below = render(&mut renderer, &low.world);
    save(&below, "hair-light-below.png");
    let from_below = highlight_height(&below);
    assert!(
        (from_below - from_above).abs() > 0.03,
        "the primary highlight moves along the strand: {from_above:.3} then {from_below:.3}",
    );

    // And the tilt itself is what moves it: the same light, the cuticle turned the other way.
    let mut flipped = scene(&mut renderer, &groom, Vec3::new(-0.3, -1.0, -0.55), true);
    flipped
        .world
        .get_mut::<HairRenderer>(flipped.hair)
        .expect("the groom is there")
        .material
        .cuticle_tilt = 7.5;
    let turned = render(&mut renderer, &flipped.world);
    save(&turned, "hair-cuticle-flipped.png");
    let shifted = highlight_height(&turned);
    assert!(
        (shifted - from_above).abs() > 0.01,
        "the cuticle tilt is what shifts it: {from_above:.3} then {shifted:.3}",
    );
}

/// Deep opacity maps: the hair on the far side of a head from the light has the near side's
/// hair between it and the light, so it is darker. Without the maps the two sides are lit the
/// same, which is what a groom with no self-shadow looks like.
#[test]
fn deep_opacity_darkens_the_far_side_of_a_head() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let groom = scalp(6, 44, 14, 0.1);
    let scene = scene(&mut renderer, &groom, Vec3::new(1.0, -0.25, -0.3), true);

    renderer.set_hair_settings(HairSettings {
        self_shadow: false,
        ..Default::default()
    });
    let without = render(&mut renderer, &scene.world);
    save(&without, "hair-no-self-shadow.png");
    assert!(!renderer.stats().hair.deep_opacity);

    renderer.set_hair_settings(HairSettings {
        self_shadow: true,
        ..Default::default()
    });
    let with = render(&mut renderer, &scene.world);
    save(&with, "hair-self-shadow.png");
    assert!(renderer.stats().hair.deep_opacity);

    // The light travels towards +X, so it comes from screen left and the shadowed half of a
    // head is the right of the frame.
    let bare = read(&without, true);
    let shadowed = read(&with, true);
    assert!(
        shadowed.far_side < bare.far_side * 0.93,
        "self-shadow darkens the far side: {} against {}",
        shadowed.far_side,
        bare.far_side,
    );
    // And it is a shadow rather than a dimmer: the frame as a whole loses less than the far
    // side does.
    assert!(
        shadowed.hair > shadowed.far_side * 0.9,
        "the lit side is still lit: {} against {}",
        shadowed.hair,
        shadowed.far_side,
    );
}

// ----- levels of detail ---------------------------------------------------------------------

/// Cards are the far level of detail and the whole of hair on the Downlevel tier, and they have
/// to be the same head as the strands at the distance the two swap over.
#[test]
fn cards_and_strands_agree_at_the_distance_they_cross_over() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    // Cards are a dithered cutout and the dither is resolved by the temporal filter, so the
    // comparison is of what the filter settles on rather than of one frame of ordered noise.
    renderer.set_post_settings(PostSettings {
        anti_aliasing: AntiAliasing::Taa,
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        ..Default::default()
    });
    let groom = scalp(6, 44, 14, 0.1);
    let mut scene = scene(&mut renderer, &groom, Vec3::new(-0.4, -1.0, -0.5), true);
    let settle = |renderer: &mut Renderer, world: &World| {
        for _ in 0..15 {
            renderer.render_world(world).expect("the frame renders");
        }
        renderer.read_pixels().expect("the frame reads back")
    };

    // Strands only, then cards only, at one distance: what the crossover shows on each side of
    // itself.
    let set = |world: &mut World, entity: Entity, cards: f32, strands: f32| {
        let hair = world
            .get_mut::<HairRenderer>(entity)
            .expect("the groom is there");
        hair.material.lod_cards = cards;
        hair.material.lod_strands = strands;
    };
    set(&mut scene.world, scene.hair, 0.0, 1.0);
    let with_strands = settle(&mut renderer, &scene.world);
    save(&with_strands, "hair-strands.png");
    let strand_stats = renderer.stats().hair;

    set(&mut scene.world, scene.hair, 1e9, 2e9);
    let with_cards = settle(&mut renderer, &scene.world);
    save(&with_cards, "hair-cards.png");
    let card_stats = renderer.stats().hair;

    assert!(strand_stats.strands > 0 && strand_stats.cards == 0);
    assert!(card_stats.cards > 0 && card_stats.strands == 0);
    let agreement = ssim(&with_strands, &with_cards);
    assert!(
        agreement >= 0.9,
        "cards and strands agree at the switch: SSIM {agreement:.3}",
    );
}

/// The Downlevel tier has no compute and no storage buffers: it draws the cards and touches
/// neither.
#[test]
fn the_downlevel_tier_draws_cards_and_runs_no_compute_pass() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, SIZE) else {
        return;
    };
    let groom = scalp(5, 32, 10, 0.1);
    let scene = scene(&mut renderer, &groom, Vec3::new(-0.4, -1.0, -0.5), true);
    let frame = render(&mut renderer, &scene.world);
    save(&frame, "hair-downlevel.png");
    let stats = renderer.stats().hair;
    assert_eq!(stats.grooms, 1);
    assert!(
        stats.cards > 0,
        "the cards are what a Downlevel frame draws"
    );
    assert_eq!(stats.strands, 0, "no strands");
    assert_eq!(stats.points, 0, "and so nothing to expand");
    assert!(!stats.compute, "and no compute pass");
    assert!(!stats.deep_opacity, "and no opacity maps");
    // It drew something: the head and the cards over it.
    let lit = (0..frame.height)
        .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
        .filter(|&(x, y)| frame.pixel(x, y)[0] > 8)
        .count();
    assert!(
        lit > 200,
        "the Downlevel frame has hair in it: {lit} pixels"
    );
}

// ----- what hair leaves alone -----------------------------------------------------------------

/// A scene with no hair renders exactly as it did before there was any: no pass is added, and
/// nothing about the frame changes. Away from the groom, the pixels are the same either way.
#[test]
fn hair_leaves_the_rest_of_the_frame_exactly_as_it_was() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let groom = scalp(5, 32, 10, 0.1);
    let bare = scene(&mut renderer, &groom, Vec3::new(-0.4, -1.0, -0.5), false);
    let without = render(&mut renderer, &bare.world);
    let again = render(&mut renderer, &bare.world);
    assert_eq!(
        without.rgba8, again.rgba8,
        "a scene whose hair is hidden repeats",
    );
    assert_eq!(
        renderer.stats().hair,
        Default::default(),
        "and draws nothing"
    );

    let with = scene(&mut renderer, &groom, Vec3::new(-0.4, -1.0, -0.5), true);
    let haired = render(&mut renderer, &with.world);
    save(&haired, "hair-over-head.png");
    assert!(renderer.stats().hair.grooms == 1);

    // The corners are as far from a head-sized groom as the frame goes: hair may not have
    // touched a single byte of them.
    let corner = |image: &ImageData, x: u32, y: u32| image.pixel(x, y);
    let mut changed = 0;
    for (x, y) in [(0, 0), (SIZE - 1, 0), (0, SIZE - 1), (SIZE - 1, SIZE - 1)] {
        for step in 0..12 {
            let (x, y) = (x.min(SIZE - 1 - step), y.min(SIZE - 1 - step));
            if corner(&without, x, y) != corner(&haired, x, y) {
                changed += 1;
            }
        }
    }
    assert_eq!(
        changed, 0,
        "hair changed {changed} pixels it does not cover"
    );
}

// ----- physics --------------------------------------------------------------------------------

/// The guides of the test scalp, in the order `ackee_anim` wants them: `HAIR_POINTS` a strand,
/// resampled exactly as the upload resamples them.
fn guide_points(renderer: &Renderer, groom: Handle<GpuGroom>) -> (Vec<glam::Vec3>, Vec<u32>) {
    let guides = renderer.groom_guides(groom).expect("the groom is uploaded");
    let points = guides
        .iter()
        .map(|p| glam::Vec3::new(p.x, p.y, p.z))
        .collect::<Vec<_>>();
    let first = (0..points.len() / HAIR_POINTS)
        .map(|strand| (strand * HAIR_POINTS) as u32)
        .collect();
    (points, first)
}

/// The compute simulation against the one on the CPU. They are the same solver in the same
/// order and are not expected to agree bit for bit -- a GPU may fuse a multiply and an add
/// where the CPU did not -- so what is checked is that it stays finite, keeps its segment
/// lengths, stays out of the skull, and ends up near where the CPU put it.
#[test]
fn the_compute_simulation_stays_near_the_cpu_one() {
    use ackee_anim::xpbd::{Capsule, StrandSettings, StrandSim};

    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64) else {
        return;
    };
    let groom = scalp(3, 12, 0, 0.1);
    let handle = renderer.upload_groom(&groom);
    // A skull the groom sits on rather than inside: the roots are pinned and are never pushed
    // out of anything, so a capsule that swallowed them would be a test of nothing.
    let skull = HairCapsule {
        a: Vec3::new(0.0, -0.03, 0.0),
        b: Vec3::new(0.0, 0.0, 0.0),
        radius: 0.075,
    };
    let physics = HairPhysics::default();

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.6).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 8.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5).normalize(), Vec3::Y),
        DirectionalLight::default(),
    ));
    let hair = world.spawn_bundle((
        Transform::default(),
        HairRenderer {
            groom: handle,
            simulate: true,
            capsules: vec![skull],
            root: HairRoot::Transform(Mat4::IDENTITY),
            physics,
            material: HairMaterial {
                lod_cards: 0.0,
                lod_strands: 1.0,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    let (points, first) = guide_points(&renderer, handle);
    for _ in 0..60 {
        renderer.step_hair(1.0 / 60.0);
        renderer.render_world(&world).expect("a frame renders");
    }
    let Some(gpu) = renderer.read_hair_guides(hair) else {
        eprintln!("skipping: the guides could not be read back");
        return;
    };
    assert_eq!(gpu.len(), points.len());

    let mut cpu = StrandSim::new(&points, &first);
    cpu.reset(glam::Mat4::IDENTITY);
    let settings = StrandSettings {
        shape: physics.shape,
        wind: physics.wind,
        seed: 0,
        step: ackee_anim::xpbd::StepSettings {
            gravity: glam::Vec3::new(physics.gravity.x, physics.gravity.y, physics.gravity.z),
            damping: physics.damping,
            substeps: physics.substeps,
            iterations: physics.iterations,
            collision_margin: physics.collision_margin,
            friction: physics.friction,
        },
    };
    let capsule = Capsule {
        a: glam::Vec3::new(skull.a.x, skull.a.y, skull.a.z),
        b: glam::Vec3::new(skull.b.x, skull.b.y, skull.b.z),
        radius: skull.radius,
    };
    for _ in 0..60 {
        cpu.step(
            glam::Mat4::IDENTITY,
            &[capsule],
            glam::Vec3::ZERO,
            &settings,
            1.0 / 60.0,
        );
    }

    let mut worst = 0.0f32;
    for (index, (gpu, cpu)) in gpu.iter().zip(cpu.positions()).enumerate() {
        assert!(gpu.is_finite(), "point {index} is {gpu}");
        let gpu = glam::Vec3::new(gpu.x, gpu.y, gpu.z);
        worst = worst.max(gpu.distance(*cpu));
        if index % HAIR_POINTS == 0 {
            // A root is pinned to the scalp and is not pushed out of anything.
            continue;
        }
        let nearest = glam::Vec3::new(0.0, gpu.y.clamp(skull.a.y, skull.b.y), 0.0);
        assert!(
            gpu.distance(nearest) > skull.radius - 0.02,
            "point {index} is inside the head at {gpu}",
        );
    }
    // A centimetre over a five-centimetre strand: the same simulation, not the same arithmetic.
    assert!(worst < 0.012, "the two solvers part by {worst} m");

    // Roots hold: the strand is pinned where the groom put it however hard it swings.
    for strand in 0..first.len() {
        let root = gpu[strand * HAIR_POINTS];
        let groomed = points[strand * HAIR_POINTS];
        assert!(
            (root.x - groomed.x).abs() < 1e-4
                && (root.y - groomed.y).abs() < 1e-4
                && (root.z - groomed.z).abs() < 1e-4,
            "strand {strand} has come off the scalp",
        );
    }
}

/// The path that has to repeat exactly is the one the engine steps and hashes: the renderer
/// takes the points as given and does nothing to them, so two runs of the same list are the
/// same frame, byte for byte.
#[test]
fn guides_handed_in_by_the_engine_render_the_same_frame_twice() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let groom = scalp(5, 28, 8, 0.1);
    let handle = renderer.upload_groom(&groom);
    let rest = renderer
        .groom_guides(handle)
        .expect("the groom is uploaded")
        .to_vec();
    // A pose that is not the rest one, so the test is of the supplied list rather than of the
    // fallback behind it.
    let posed: Arc<[Vec3]> = rest
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let along = (index % HAIR_POINTS) as f32 / (HAIR_POINTS - 1) as f32;
            *point + Vec3::new(0.02 * along * along, -0.03 * along, 0.0)
        })
        .collect::<Vec<_>>()
        .into();

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.62).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            fov_y_radians: 40f32.to_radians(),
            near: 0.02,
            far: 8.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.5).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.02, 0.02, 0.025],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        HairRenderer {
            groom: handle,
            guides: Some(posed.clone()),
            simulate: false,
            material: HairMaterial {
                lod_cards: 0.0,
                lod_strands: 1.0,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    // The first frame has no previous pose, so the comparison starts at the second.
    render(&mut renderer, &world);
    let first = render(&mut renderer, &world);
    let second = render(&mut renderer, &world);
    assert_eq!(first.rgba8, second.rgba8, "the supplied path repeats");
    assert_eq!(renderer.stats().hair.cpu_guides, 1);
    assert_eq!(
        renderer.stats().hair.simulated,
        0,
        "the renderer stepped nothing"
    );
}
