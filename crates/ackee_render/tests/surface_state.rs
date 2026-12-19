//! The surface state: wet surfaces and puddles (21f) and snow cover, accumulation and tracks
//! (21g), as the renderer draws them.
//!
//! Everything here feeds the renderer an image it built itself rather than a
//! `SurfaceGrid`: what the grid decides is `ackee_engine`'s business and is tested there, and
//! what is tested here is what the shaders do with the four channels once they have them.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, ReflectionMode,
    Reflections, RenderError, Renderer, SURFACE_RESOLUTION, SurfaceStateFrame, TerrainDesc,
    TerrainLayerLook, TerrainRenderer, Tier,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// The window every image here covers: 256 texels of 2 m, centred on the origin, which is the
/// grid's own window and the one the engine packs.
const CELL: f32 = 2.0;
const ORIGIN: [f32; 2] = [
    -(SURFACE_RESOLUTION as f32) * CELL / 2.0,
    -(SURFACE_RESOLUTION as f32) * CELL / 2.0,
];

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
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

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    }
}

/// An image of the window, a texel at a time, from the world position of its centre.
fn paint(mut texel: impl FnMut(f32, f32) -> [u8; 4]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SURFACE_RESOLUTION * SURFACE_RESOLUTION * 4) as usize);
    for z in 0..SURFACE_RESOLUTION {
        for x in 0..SURFACE_RESOLUTION {
            let px = ORIGIN[0] + (x as f32 + 0.5) * CELL;
            let pz = ORIGIN[1] + (z as f32 + 0.5) * CELL;
            rgba.extend_from_slice(&texel(px, pz));
        }
    }
    rgba
}

/// One state, everywhere.
fn everywhere(texel: [u8; 4]) -> Vec<u8> {
    paint(|_, _| texel)
}

/// The frame the renderer is fed. The version has to differ between images, or the upload is
/// skipped as one the renderer already holds -- which is exactly what it is for.
fn state(rgba: &[u8], version: u64) -> SurfaceStateFrame<'_> {
    SurfaceStateFrame {
        origin: ORIGIN,
        cell_size: CELL,
        resolution: SURFACE_RESOLUTION,
        rgba,
        exposure: &[],
        detail: &[],
        deep: &[],
        version,
    }
}

fn luminance(pixel: [u8; 4]) -> f32 {
    (0.2126 * f32::from(pixel[0]) + 0.7152 * f32::from(pixel[1]) + 0.0722 * f32::from(pixel[2]))
        / 255.0
}

/// The mean and the brightest luminance over a rectangle of the image.
fn region(image: &ImageData, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> (f32, f32) {
    let mut total = 0.0;
    let mut peak: f32 = 0.0;
    let mut count = 0.0;
    for row in y {
        for column in x.clone() {
            let l = luminance(image.pixel(column, row));
            total += l;
            peak = peak.max(l);
            count += 1.0;
        }
    }
    (total / count, peak)
}

fn whole(image: &ImageData) -> (f32, f32) {
    region(image, 0..WIDTH, 0..HEIGHT)
}

/// How many pixels of a rectangle differ between two frames, and how much brighter the second
/// is over exactly those pixels.
///
/// A mean over half the frame measures the background too, and the background is most of it;
/// this measures the surface the test is about and nothing else.
fn changed(
    before: &ImageData,
    after: &ImageData,
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
) -> (usize, f32) {
    let mut count = 0;
    let mut delta = 0.0;
    for row in y {
        for column in x.clone() {
            let a = before.pixel(column, row);
            let b = after.pixel(column, row);
            if a == b {
                continue;
            }
            count += 1;
            delta += luminance(b) - luminance(a);
        }
    }
    (count, delta / count.max(1) as f32)
}

/// A floor lit so that the mirror direction of the sun comes back to the camera: a matte floor
/// shows nothing of it and a wet one shows a highlight, which is the difference the test is
/// about.
///
/// The camera sits above and behind the origin looking at it, so screen left is -X.
fn floor_scene(renderer: &mut Renderer, porosity: f32, weather: bool) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 500.0,
            clear_color: [0.02, 0.02, 0.04, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        // Travelling down and away from the camera, so what it reflects off a flat floor comes
        // straight back up the view.
        Transform::default().looking_to(Vec3::new(0.0, -1.0, 1.0), Vec3::Y),
        DirectionalLight {
            shadows: false,
            // Dim, so that a matte floor is well short of clipping and the highlight the water
            // puts on it has somewhere to go.
            intensity: 1.0,
            ambient: [0.02, 0.02, 0.03],
            ..Default::default()
        },
    ));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.55, 0.55, 0.55, 1.0],
        // Matte, so that the polish the water puts on it is unmistakable.
        roughness: 0.9,
        porosity,
        weather,
        ..Default::default()
    });
    let floor = renderer.upload_mesh(&MeshData::plane(120.0, 1.0));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Done-when: after rain, open ground is wet and the floor under a roof is not — and wet means
/// darker (the water fills the pores) and glossier (it is a mirror of a surface, not a matte
/// one).
///
/// The roof here is a region of the image rather than a mesh: what keeps a barn floor dry is
/// the sky-exposure map, and by the time the renderer sees the state that decision has already
/// been made. What is checked is that the renderer honours it per texel, with an edge where
/// the grid says there is one.
#[test]
fn wet_ground_is_darker_and_glossier_and_the_dry_patch_is_untouched() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = floor_scene(&mut renderer, 0.5, true);
    let dry = everywhere([0, 0, 0, 0]);
    let wet = everywhere([255, 0, 0, 0]);
    // Wet in the open (-X), dry under the roof (+X).
    let split = paint(|x, _| match x < 0.0 {
        true => [255, 0, 0, 0],
        false => [0, 0, 0, 0],
    });
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();

        renderer.set_surface_state(Some(state(&dry, 1)));
        let dry_image = render(&mut renderer, &world);
        save(&dry_image, &format!("surface_dry_{tier:?}.png"));
        let (dry_mean, dry_peak) = whole(&dry_image);

        renderer.set_surface_state(Some(state(&wet, 2)));
        let wet_image = render(&mut renderer, &world);
        save(&wet_image, &format!("surface_wet_{tier:?}.png"));
        let (wet_mean, wet_peak) = whole(&wet_image);

        assert!(
            wet_mean < dry_mean * 0.95,
            "wet ground should be darker than dry on {tier:?}: {wet_mean} against {dry_mean}",
        );
        assert!(
            wet_peak > dry_peak * 1.1,
            "wet ground should be glossier than dry on {tier:?}, so its brightest pixel is \
             the highlight rather than the surface: {wet_peak} against {dry_peak}",
        );

        renderer.set_surface_state(Some(state(&split, 3)));
        let split_image = render(&mut renderer, &world);
        save(&split_image, &format!("surface_split_{tier:?}.png"));
        // The near ground, a margin in from the middle: neither side measures the edge
        // between them, and neither measures the highlight, which sits at the screen's centre
        // where the mirror direction of the sun comes back.
        let rows = HEIGHT * 3 / 4..HEIGHT;
        let open = region(&split_image, 0..WIDTH / 2 - 24, rows.clone());
        let roofed = region(&split_image, WIDTH / 2 + 24..WIDTH, rows.clone());
        assert!(
            open.0 < roofed.0 * 0.95,
            "the open half should be wetter, and so darker, than the half the grid kept dry \
             on {tier:?}: {} against {}",
            open.0,
            roofed.0,
        );
        let dry_side = region(&dry_image, WIDTH / 2 + 24..WIDTH, rows);
        assert!(
            (roofed.0 - dry_side.0).abs() < 0.01,
            "the dry half should shade as it does with nothing wet anywhere on {tier:?}: {} \
             against {}",
            roofed.0,
            dry_side.0,
        );
    }
}

/// A material that opts out of the weather is not weathered, however wet the grid says the
/// ground under it is.
#[test]
fn a_material_with_weather_off_stays_dry() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = floor_scene(&mut renderer, 0.5, false);
    let dry = everywhere([0, 0, 0, 0]);
    let wet = everywhere([255, 0, 0, 0]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_surface_state(Some(state(&dry, 11)));
        let dry_image = render(&mut renderer, &world);
        renderer.set_surface_state(Some(state(&wet, 12)));
        let wet_image = render(&mut renderer, &world);
        assert_eq!(
            dry_image.rgba8, wet_image.rgba8,
            "an interior's material should not notice the weather on {tier:?}",
        );
    }
}

/// Done-when: a puddle forms in a hollow and reflects a red cube.
///
/// The hollow is the cooked puddle mask; how far up it the water has come is the wetness. What
/// the water shows is found through whichever reflection path the scene has -- here the
/// screen-space trace, which is the one both a Full-tier GPU without ray queries and one with
/// them can run. Screen-space reflections are the Full tier's, so this is that tier's test.
#[test]
fn a_puddle_reflects_a_red_cube() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the screen-space trace is the Full tier's");
        return;
    }
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        reflections: Some(Reflections {
            mode: ReflectionMode::ScreenSpace,
            reach: 60.0,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut world = World::new();
    // Low and close to the water, which is where a puddle shows anything at all: a mirror seen
    // from straight above shows the sky and nothing else.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.6, 9.0).looking_at(Vec3::new(0.0, 0.3, -2.0), Vec3::Y),
        Camera {
            far: 500.0,
            clear_color: [0.01, 0.01, 0.02, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    let ground = renderer.create_material(MaterialDesc {
        base_color: [0.25, 0.25, 0.25, 1.0],
        roughness: 0.95,
        ..Default::default()
    });
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: ground,
        },
    ));
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.02, 0.0, 0.0, 1.0],
        emissive: [14.0, 0.0, 0.0],
        roughness: 1.0,
        // A lamp is not a thing the rain wets, and this one has to stay red.
        weather: false,
        ..Default::default()
    });
    let cube = renderer.upload_mesh(&MeshData::cube(2.4));
    let cube_entity = world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, -6.0),
        MeshRenderer {
            mesh: cube,
            material: red,
        },
    ));

    // The hollow: the near half of the ground, wet to the brim.
    let puddle = paint(|_, z| match z > -4.0 {
        true => [255, 0, 0, 255],
        false => [0, 0, 0, 0],
    });
    let dry = everywhere([0, 0, 0, 0]);

    // Where the cube's reflection lands: the water just in front of it, which is the band
    // below the horizon and under the cube itself.
    let rows = HEIGHT / 2..HEIGHT * 3 / 4;
    let columns = WIDTH / 2 - 30..WIDTH / 2 + 30;
    let redness = |image: &ImageData| {
        let mut total = 0.0;
        let mut count = 0.0;
        for row in rows.clone() {
            for column in columns.clone() {
                let p = image.pixel(column, row);
                total += f32::from(p[0]) - 0.5 * (f32::from(p[1]) + f32::from(p[2]));
                count += 1.0;
            }
        }
        total / count
    };

    // Twice each: the screen-space trace reads the previous frame's colour, so the first frame
    // after a change reflects the frame before the change.
    renderer.set_surface_state(Some(state(&dry, 21)));
    render(&mut renderer, &world);
    let bare = render(&mut renderer, &world);
    save(&bare, "surface_puddle_off.png");

    renderer.set_surface_state(Some(state(&puddle, 22)));
    render(&mut renderer, &world);
    let filled = render(&mut renderer, &world);
    save(&filled, "surface_puddle_on.png");

    // The same puddle with nothing to reflect, which is what says the red came from the cube
    // and not from the sky, the light or the water itself.
    world.despawn(cube_entity);
    render(&mut renderer, &world);
    let empty = render(&mut renderer, &world);
    save(&empty, "surface_puddle_no_cube.png");

    let with_cube = redness(&filled);
    let without_cube = redness(&empty);
    assert_ne!(
        bare.rgba8, filled.rgba8,
        "filling the hollow should change the frame",
    );
    assert!(
        with_cube > without_cube + 2.0,
        "the puddle should show the red cube: {with_cube} against {without_cube} with the \
         cube taken away",
    );
}

/// Done-when: cover on flat ground and none on a 60° cliff.
///
/// Two planes in one frame, one flat and one tilted sixty degrees from horizontal -- which puts
/// its normal's Y at exactly a half, the foot of the band the cover is shaped by. The flat one
/// goes white; the steep one is not touched at all.
#[test]
fn snow_settles_on_flat_ground_and_not_on_a_sixty_degree_face() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 14.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            far: 500.0,
            clear_color: [0.02, 0.02, 0.04, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    let dark = renderer.create_material(MaterialDesc {
        base_color: [0.08, 0.07, 0.06, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let plane = renderer.upload_mesh(&MeshData::plane(8.0, 1.0));
    // Flat, on the left.
    world.spawn_bundle((
        Transform::from_xyz(-5.0, 0.0, 0.0),
        MeshRenderer {
            mesh: plane,
            material: dark,
        },
    ));
    // Tilted sixty degrees from horizontal, on the right: its normal's Y is cos 60°.
    world.spawn_bundle((
        Transform {
            rotation: ackee_core::math::Quat::from_rotation_x(60f32.to_radians()),
            ..Transform::from_xyz(5.0, 2.0, 0.0)
        },
        MeshRenderer {
            mesh: plane,
            material: dark,
        },
    ));

    let bare = everywhere([0, 0, 0, 0]);
    let snowed = everywhere([0, 255, 0, 0]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_surface_state(Some(state(&bare, 31)));
        let bare_image = render(&mut renderer, &world);
        save(&bare_image, &format!("surface_snow_off_{tier:?}.png"));
        renderer.set_surface_state(Some(state(&snowed, 32)));
        let snow_image = render(&mut renderer, &world);
        save(&snow_image, &format!("surface_snow_on_{tier:?}.png"));

        let left = 0..WIDTH / 2 - 10;
        let right = WIDTH / 2 + 10..WIDTH;
        let rows = 0..HEIGHT;
        let (flat_pixels, flat_delta) = changed(&bare_image, &snow_image, left, rows.clone());
        let (steep_pixels, _) = changed(&bare_image, &snow_image, right, rows);
        assert!(
            flat_pixels > 1000,
            "snow should cover the flat ground on {tier:?}, and it covered {flat_pixels} \
             pixels of it",
        );
        assert!(
            flat_delta > 0.3,
            "what it covered should go white on {tier:?}: it went brighter by {flat_delta}",
        );
        assert_eq!(
            steep_pixels, 0,
            "a sixty-degree face should keep none of it on {tier:?}, and {steep_pixels} of \
             its pixels changed",
        );
    }
}

/// Done-when: a track pressed into the snow lowers the terrain.
///
/// A flat terrain with a bright marker plane a quarter of a metre below it: with nothing
/// trodden into the snow the terrain hides the marker, and with a track at full depth over half
/// a metre of snow the ground drops below it and the marker shows through. Geometry rather than
/// shading, which is what the vertex stage is being asked about.
#[test]
fn a_track_lowers_the_terrain_under_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // 2 × 2 tiles of 128 m, all at one height.
    let asset = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("ground")], |_, _| 6553);
    let height = 6553.0 / 65535.0 * 100.0;
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, height + 16.0, 0.01)
            .looking_at(Vec3::new(0.0, height, 0.0), Vec3::Y),
        Camera {
            far: 900.0,
            clear_color: [0.02, 0.02, 0.04, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    let desc = TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 256.0,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.3, 0.3, 0.3],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 16,
    };
    let terrain = renderer.create_terrain(&desc);
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
    // The marker, a quarter of a metre down: half of the half-metre a full track presses out
    // of full snow, so it is hidden before and showing after.
    let marker_material = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        emissive: [0.0, 6.0, 0.0],
        // The marker is not ground and takes no snow, or it would go white with everything
        // else and stop being a marker.
        weather: false,
        ..Default::default()
    });
    let marker = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    world.spawn_bundle((
        Transform::from_xyz(0.0, height - 0.25, 0.0),
        MeshRenderer {
            mesh: marker,
            material: marker_material,
        },
    ));

    let untrodden = everywhere([0, 255, 0, 0]);
    let trodden = everywhere([0, 255, 255, 0]);
    let green = |image: &ImageData| {
        let mut count = 0;
        for row in 0..HEIGHT {
            for column in 0..WIDTH {
                let p = image.pixel(column, row);
                if p[1] > 150 && p[0] < 100 && p[2] < 100 {
                    count += 1;
                }
            }
        }
        count
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_surface_state(Some(state(&untrodden, 41)));
        let smooth = render(&mut renderer, &world);
        save(&smooth, &format!("surface_track_off_{tier:?}.png"));
        renderer.set_surface_state(Some(state(&trodden, 42)));
        let pressed = render(&mut renderer, &world);
        save(&pressed, &format!("surface_track_on_{tier:?}.png"));
        let before = green(&smooth);
        let after = green(&pressed);
        assert!(
            before < (WIDTH * HEIGHT / 100) as usize,
            "the terrain should hide the marker before anything is trodden into it on \
             {tier:?}: {before} green pixels",
        );
        assert!(
            after > (WIDTH * HEIGHT / 4) as usize,
            "a full track over full snow should press the terrain below the marker on \
             {tier:?}: {after} green pixels against {before}",
        );
    }
}

/// A scene with no surface state renders the frame it always rendered.
///
/// The contract the whole feature rests on, and the reason the shaders test the window's width
/// rather than a texel: `None` reads nothing, writes nothing and changes nothing, so every
/// scene written before there was weather draws byte for byte what it drew. Both tiers, and
/// after the feature has been on, because a frame that leaves something behind only shows it
/// on the way back.
#[test]
fn switched_off_is_byte_for_byte_the_frame_before_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = floor_scene(&mut renderer, 0.5, true);
    let wet = everywhere([255, 200, 0, 255]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        // Never fed: what every scene without weather draws.
        let plain = render(&mut renderer, &world);
        save(&plain, &format!("surface_none_{tier:?}.png"));

        renderer.set_surface_state(None);
        assert!(!renderer.surface_state());
        assert_eq!(
            plain.rgba8,
            render(&mut renderer, &world).rgba8,
            "feeding None should be the same as never feeding anything on {tier:?}",
        );

        renderer.set_surface_state(Some(state(&wet, 51)));
        assert!(renderer.surface_state());
        let weathered = render(&mut renderer, &world);
        assert_ne!(
            plain.rgba8, weathered.rgba8,
            "a wet, snowy, puddled ground should change the image on {tier:?}",
        );

        renderer.set_surface_state(None);
        assert_eq!(
            plain.rgba8,
            render(&mut renderer, &world).rgba8,
            "switching the surface state off should give the frame back exactly on {tier:?}",
        );
    }
}

/// The two debug views draw, on both tiers, and show something other than the lit scene.
#[test]
fn the_sky_exposure_and_wetness_views_draw() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = floor_scene(&mut renderer, 0.5, true);
    let wet = paint(|x, _| match x < 0.0 {
        true => [255, 0, 0, 0],
        false => [40, 0, 0, 0],
    });
    let exposure: Vec<u8> = (0..SURFACE_RESOLUTION * SURFACE_RESOLUTION)
        .map(
            |i| match (i % SURFACE_RESOLUTION) < SURFACE_RESOLUTION / 2 {
                true => 255,
                false => 0,
            },
        )
        .collect();
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_surface_state(Some(SurfaceStateFrame {
            exposure: &exposure,
            ..state(&wet, 61)
        }));
        renderer.set_debug_view(ackee_render::DebugView::None);
        let lit = render(&mut renderer, &world);
        for view in [
            ackee_render::DebugView::SkyExposure,
            ackee_render::DebugView::Wetness,
        ] {
            renderer.set_debug_view(view);
            let image = render(&mut renderer, &world);
            save(&image, &format!("surface_{:?}_{tier:?}.png", view));
            assert_ne!(
                lit.rgba8, image.rgba8,
                "{view:?} should not draw the lit scene on {tier:?}",
            );
            let left = region(&image, 0..WIDTH / 2 - 8, HEIGHT / 2..HEIGHT).0;
            let right = region(&image, WIDTH / 2 + 8..WIDTH, HEIGHT / 2..HEIGHT).0;
            assert!(
                left > right,
                "{view:?} should show the open half brighter than the sheltered one on \
                 {tier:?}: {left} against {right}",
            );
        }
        renderer.set_debug_view(ackee_render::DebugView::None);
    }
}

/// What the surface state costs the forward pass and the terrain at 1080p, on the GPU's own
/// clock. Not an assertion, a measurement: run it with
/// `cargo test -p ackee_render --test surface_state -- --ignored --nocapture` and put what it
/// prints in `docs/book/src/rendering.md`.
#[test]
#[ignore = "a measurement, not a check"]
fn what_the_surface_state_costs() {
    use ackee_core::profile;

    let mut renderer = match pollster::block_on(Renderer::headless(1920, 1080)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) => {
            eprintln!("skipping: no adapter ({e})");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    if !renderer.gpu_timing_supported() {
        eprintln!("skipping: the adapter has no timestamp queries");
        return;
    }
    println!(
        "{} ({})",
        renderer.info().adapter_name,
        renderer.info().backend
    );
    let world = floor_scene(&mut renderer, 0.5, true);
    // Wet, snowy and puddled at once, which is every branch of the shading taken.
    let everything = everywhere([220, 160, 90, 255]);
    let measure = |renderer: &mut Renderer, label: &str| {
        profile::set_enabled(true);
        profile::clear();
        for frame in 0..24 {
            profile::begin_frame(frame);
            renderer.render_world(&world).unwrap();
            renderer.read_pixels().unwrap();
            profile::end_frame();
        }
        let frames = profile::frames();
        profile::set_enabled(false);
        let times: Vec<f64> = frames
            .iter()
            .flat_map(|f| f.scopes.iter())
            .filter(|s| s.thread == profile::GPU_THREAD && s.name == "GPU forward pass")
            .map(|s| s.duration.as_secs_f64() * 1000.0)
            .collect();
        let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
        println!("{label}: {mean:.3} ms over {} frames", times.len());
        mean
    };
    for tier in tiers(&renderer).to_vec() {
        renderer.set_tier(tier).unwrap();
        renderer.set_surface_state(None);
        let off = measure(
            &mut renderer,
            &format!("{tier:?} forward, no surface state"),
        );
        renderer.set_surface_state(Some(state(&everything, 71)));
        let on = measure(
            &mut renderer,
            &format!("{tier:?} forward, wet + snow + puddle"),
        );
        println!(
            "{tier:?}: the surface state costs {:.3} ms at 1080p",
            on - off
        );
    }
}
