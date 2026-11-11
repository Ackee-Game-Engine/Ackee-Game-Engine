//! Precipitation: the field of drops around the camera, what it lands on, and the top-down
//! map that keeps it out from under a roof.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::precipitation::{RAIN_EXTENT, RAIN_FALL_SPEED, TICK_SECONDS};
use ackee_render::{
    Camera, DebugView, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings,
    PrecipitationFrame, PrecipitationKind, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// Where the floor of the test scenes is, and where the roof over half the field is.
const FLOOR_Y: f32 = -6.0;
const ROOF_Y: f32 = 8.0;
/// The roof covers x from 0 to this, and the whole of z.
const ROOF_WIDTH: f32 = 20.0;

/// Ticks in one fall: at 9 m/s through a 30 m box, two hundred of them exactly, so a run of
/// this many ticks is a whole number of falls for every drop whatever its phase.
fn fall_ticks() -> u64 {
    let period = f64::from(RAIN_EXTENT.y) / f64::from(RAIN_FALL_SPEED) / TICK_SECONDS;
    assert!(
        (period - period.round()).abs() < 1e-9,
        "the fall does not land on a tick boundary: {period}"
    );
    period.round() as u64
}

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

/// Rain falling straight down: no wind, so a drop's only motion is its fall and the counting
/// below is about the fall and nothing else.
fn rain(tick: u64) -> PrecipitationFrame {
    PrecipitationFrame {
        kind: PrecipitationKind::Rain,
        intensity: 0.1,
        wind: Vec3::ZERO,
        gust: 0.0,
        tick,
        seed: 0xacee_5eed,
    }
}

/// A camera at the origin looking along -Z, a sun, and nothing else.
fn empty_scene(camera: Vec3) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(camera.x, camera.y, camera.z)
            .looking_at(camera + Vec3::new(0.0, 0.0, -10.0), Vec3::Y),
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
    world
}

/// The camera in a box: a floor wider than the whole field of rain, and a roof over half of
/// it. Every drop has something under it, and half of them have something over them.
fn boxed_scene(renderer: &mut Renderer, camera: Vec3) -> World {
    let mut world = empty_scene(camera);
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    // Wider than the field, so the occlusion map has a height under every drop in it.
    let floor = renderer.upload_mesh(&MeshData::plane(120.0, 1.0));
    world.spawn_bundle((
        Transform::from_xyz(camera.x, FLOOR_Y, camera.z),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    let mut roof_data = MeshData::plane(1.0, 1.0);
    for position in &mut roof_data.positions {
        position[0] *= ROOF_WIDTH;
        position[2] *= 120.0;
    }
    let roof = renderer.upload_mesh(&roof_data);
    world.spawn_bundle((
        Transform::from_xyz(camera.x + ROOF_WIDTH * 0.5, ROOF_Y, camera.z),
        MeshRenderer {
            mesh: roof,
            material,
        },
    ));
    world
}

/// Renders `ticks` frames of rain, one tick each, starting after a priming frame that gives
/// the field a previous frame to be measured against. Returns the counters over the run.
fn fall(
    renderer: &mut Renderer,
    world: &World,
    first: u64,
    ticks: u64,
) -> ackee_render::PrecipitationCounters {
    renderer.set_precipitation(Some(rain(first)));
    renderer.render_world(world).unwrap();
    renderer.reset_precipitation_counters();
    for tick in first + 1..=first + ticks {
        renderer.set_precipitation(Some(rain(tick)));
        renderer.render_world(world).unwrap();
    }
    renderer.precipitation_counters()
}

/// A scene with no weather in it renders the frame it always rendered.
///
/// The whole point of the feature being off rather than idling: `None` touches nothing, and
/// neither does an intensity of zero, so every scene written before there was weather draws
/// byte for byte what it drew. Both tiers, because both have a path that could have left
/// something behind.
#[test]
fn switched_off_is_byte_for_byte_the_frame_before_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_precipitation(None);
        renderer.render_world(&world).unwrap();
        let plain = renderer.read_pixels().unwrap();
        save(&plain, &format!("precipitation_off_{tier:?}.png"));

        // Rain, so that the comparison below is not comparing nothing with nothing.
        renderer.set_precipitation(Some(rain(120)));
        renderer.render_world(&world).unwrap();
        let wet = renderer.read_pixels().unwrap();
        save(&wet, &format!("precipitation_on_{tier:?}.png"));
        assert_ne!(
            plain.rgba8, wet.rgba8,
            "rain should change the image on {tier:?}"
        );

        renderer.set_precipitation(None);
        renderer.render_world(&world).unwrap();
        assert_eq!(
            plain.rgba8,
            renderer.read_pixels().unwrap().rgba8,
            "switching precipitation off should give the frame back exactly, on {tier:?}"
        );
        renderer.set_precipitation(Some(PrecipitationFrame {
            intensity: 0.0,
            ..rain(120)
        }));
        renderer.render_world(&world).unwrap();
        assert_eq!(
            plain.rgba8,
            renderer.read_pixels().unwrap().rgba8,
            "an intensity of zero should be the feature off, on {tier:?}"
        );
    }
}

/// The same tick draws the same frame.
///
/// Nothing about the field is integrated: a drop's place is a function of its index, the seed
/// and the tick, so drawing one tick twice is drawing one frame twice. This is what a replay
/// of a storm rests on, and what would break the moment anything in the pass depended on the
/// order the GPU happened to run its workgroups in.
#[test]
fn the_same_tick_draws_the_same_frame_twice() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        // Run up to the tick rather than jumping to it, so that the frame before it is the
        // frame before it and the comparison is of two frames in the same state.
        // The Downlevel field culls against a copy of the occlusion map read back over a few
        // frames, so the run-up is long enough for that copy to have arrived and settled.
        for tick in 300..=316 {
            renderer.set_precipitation(Some(rain(tick)));
            renderer.render_world(&world).unwrap();
        }
        let first = renderer.read_pixels().unwrap();
        renderer.set_precipitation(Some(rain(316)));
        renderer.render_world(&world).unwrap();
        let second = renderer.read_pixels().unwrap();
        save(&first, &format!("precipitation_repeat_{tier:?}.png"));
        assert_eq!(
            first.rgba8, second.rgba8,
            "one tick drawn twice should be one frame twice, on {tier:?}"
        );
    }
}

/// In a closed box every drop that falls lands: the hits equal the falls, exactly.
///
/// The scene has a floor under the whole field and a roof over half of it, so there is
/// something under every drop. Over exactly one fall's worth of ticks each drop passes the top
/// of the box once and the surface under it once, whatever phase it started in -- so the two
/// counters are not merely close, they are equal.
#[test]
fn every_drop_that_falls_lands() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the hit buffer is a Full-tier thing");
        return;
    }
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    let counters = fall(&mut renderer, &world, 0, fall_ticks());
    let drops = rain(0).drops(true);
    assert_eq!(
        counters.spawns, drops,
        "one fall's worth of ticks is one fall each: {counters:?}"
    );
    assert_eq!(
        counters.hits, counters.spawns,
        "every drop that fell should have landed on the floor or the roof: {counters:?}"
    );
    // And the landings reached the hit buffer the splashes and the surface state read.
    let hits = renderer.precipitation_hits();
    let landed: Vec<_> = hits.iter().filter(|hit| hit.kind().is_some()).collect();
    assert!(
        !landed.is_empty(),
        "the hit buffer should hold the last landing in every slot it owns"
    );
    for hit in &landed {
        assert_eq!(hit.kind(), Some(PrecipitationKind::Rain));
        let y = hit.position().y;
        assert!(
            (y - FLOOR_Y).abs() < 0.2 || (y - ROOF_Y).abs() < 0.2,
            "a landing should be on the floor or the roof, not at {y}"
        );
    }
}

/// Under a roof, no drop reaches the floor.
///
/// The occlusion map's height under the roof is the roof, so a drop over it stops there. What
/// is checked is every drop the field placed, not what the camera can see: the point of a
/// top-down map is that it works where the camera is not looking.
#[test]
fn no_drop_reaches_the_floor_under_the_roof() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the drop buffer is a Full-tier thing");
        return;
    }
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    fall(&mut renderer, &world, 0, 40);
    let drops = renderer.precipitation_drops();
    assert!(!drops.is_empty(), "the field should have placed drops");
    let mut under_the_roof = 0;
    let mut in_the_open = 0;
    for drop in &drops {
        let [x, y, z, radius] = drop.position_radius;
        if radius <= 0.0 {
            // Landed: not drawn, and its place is where it stopped.
            continue;
        }
        let roofed = (0.0..ROOF_WIDTH).contains(&x) && z.abs() <= 60.0;
        if roofed {
            under_the_roof += 1;
            assert!(
                y >= ROOF_Y - 0.2,
                "a drawn drop at ({x}, {y}, {z}) is under the roof at {ROOF_Y}"
            );
        } else {
            in_the_open += 1;
            assert!(
                y >= FLOOR_Y - 0.2,
                "a drawn drop at ({x}, {y}, {z}) is under the floor at {FLOOR_Y}"
            );
        }
    }
    assert!(
        under_the_roof > 100 && in_the_open > 100,
        "the scene should have drops on both sides of the roof's edge: \
         {under_the_roof} roofed, {in_the_open} open"
    );
}

/// The field stays in its box after a kilometre of camera movement.
///
/// It is a lattice of world space rather than a swarm, so the tile drawn is whichever one the
/// camera is standing in: there is nothing to respawn, and nothing that can be left behind.
#[test]
fn the_field_stays_in_its_box_a_kilometre_away() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the drop buffer is a Full-tier thing");
        return;
    }
    for camera in [
        Vec3::ZERO,
        Vec3::new(1000.0, 0.0, -1000.0),
        Vec3::new(-1_000_000.0, 0.0, 0.0),
    ] {
        let world = boxed_scene(&mut renderer, camera);
        renderer.set_precipitation(Some(rain(777)));
        renderer.render_world(&world).unwrap();
        let drops = renderer.precipitation_drops();
        assert!(!drops.is_empty());
        for drop in &drops {
            let [x, y, z, _] = drop.position_radius;
            let offset = Vec3::new(x, y, z) - camera;
            assert!(
                offset.x.abs() <= RAIN_EXTENT.x
                    && offset.z.abs() <= RAIN_EXTENT.z
                    && offset.y.abs() <= RAIN_EXTENT.y,
                "a drop is {offset} from a camera at {camera}"
            );
        }
    }
}

/// The Downlevel tier's field: the same closed form on the CPU, camera-attached, kept out from
/// under the roof by the map read back from the GPU.
#[test]
fn the_downlevel_field_follows_the_camera_and_repeats() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_tier(Tier::Downlevel).unwrap();
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    renderer.set_precipitation(Some(rain(555)));
    renderer.render_world(&world).unwrap();
    let first = renderer.precipitation_drops();
    assert_eq!(
        first.len() as u32,
        rain(0).drops(false),
        "the Downlevel field is its own size"
    );
    renderer.set_precipitation(Some(rain(555)));
    renderer.render_world(&world).unwrap();
    let again = renderer.precipitation_drops();
    assert_eq!(
        first.iter().map(|d| d.position_radius).collect::<Vec<_>>(),
        again.iter().map(|d| d.position_radius).collect::<Vec<_>>(),
        "one tick should place the same drops twice"
    );
    for drop in &first {
        let [x, y, z, _] = drop.position_radius;
        let at = Vec3::new(x, y, z);
        assert!(
            at.x.abs() <= RAIN_EXTENT.x && at.z.abs() <= RAIN_EXTENT.z,
            "a drop at {at} left the box"
        );
    }
    // The occlusion map is read back over a few frames; once it has arrived, the field is
    // kept out from under the roof here as it is on the Full tier.
    for tick in 556..=580 {
        renderer.set_precipitation(Some(rain(tick)));
        renderer.render_world(&world).unwrap();
    }
    let mut roofed = 0;
    let mut open = 0;
    for drop in renderer.precipitation_drops() {
        let [x, y, z, _] = drop.position_radius;
        if (0.0..ROOF_WIDTH).contains(&x) && z.abs() <= 60.0 {
            roofed += 1;
            assert!(
                y >= ROOF_Y - 0.2,
                "a Downlevel drop at ({x}, {y}, {z}) is under the roof at {ROOF_Y}"
            );
        } else {
            open += 1;
        }
    }
    assert!(
        roofed > 20 && open > 100,
        "the scene should have drops on both sides of the roof's edge: {roofed} / {open}"
    );

    // Far away, and still around the camera.
    let far = Vec3::new(0.0, 0.0, -5000.0);
    let world = boxed_scene(&mut renderer, far);
    renderer.set_precipitation(Some(rain(556)));
    renderer.render_world(&world).unwrap();
    for drop in renderer.precipitation_drops() {
        let [x, y, z, _] = drop.position_radius;
        let offset = Vec3::new(x, y, z) - far;
        assert!(
            offset.x.abs() <= RAIN_EXTENT.x && offset.z.abs() <= RAIN_EXTENT.z,
            "a drop is {offset} from a camera at {far}"
        );
    }
}

/// The Downlevel tier takes its occlusion map up on a fixed frame, `OCCLUSION_READBACK_FRAMES`
/// after the one that copied it, and not whenever the driver happens to map the buffer: two
/// renderers running the same ticks place the same drops on every frame, the one the roof
/// arrives on included. (Taken as it arrived, D3D12 had the map one frame before Vulkan did.)
#[test]
fn the_downlevel_roof_arrives_on_the_same_frame_every_run() {
    let mut runs = Vec::new();
    for _ in 0..2 {
        let Some(mut renderer) = headless_renderer() else {
            return;
        };
        renderer.set_tier(Tier::Downlevel).unwrap();
        let world = boxed_scene(&mut renderer, Vec3::ZERO);
        let frames: Vec<Vec<[f32; 4]>> = (555..=562)
            .map(|tick| {
                renderer.set_precipitation(Some(rain(tick)));
                renderer.render_world(&world).unwrap();
                renderer
                    .precipitation_drops()
                    .iter()
                    .map(|drop| drop.position_radius)
                    .collect()
            })
            .collect();
        runs.push(frames);
    }
    for (frame, (first, second)) in runs[0].iter().zip(&runs[1]).enumerate() {
        assert_eq!(
            first, second,
            "frame {frame} placed different drops in two runs"
        );
    }
    // And the frames do cover the map's arrival: before it some drop is under the roof, and
    // by the last none is.
    let under = |drops: &[[f32; 4]]| {
        drops
            .iter()
            .filter(|[x, y, z, _]| {
                (0.0..ROOF_WIDTH).contains(x) && z.abs() <= 60.0 && *y < ROOF_Y - 0.2
            })
            .count()
    };
    assert!(under(&runs[0][0]) > 0, "no map yet on the first frame");
    assert_eq!(
        under(runs[0].last().unwrap()),
        0,
        "the map is in by the last"
    );
}

/// Snow falls too, and falls differently: slower, so a flake is still near where it started
/// long after a drop would have landed.
#[test]
fn snow_falls_slower_than_rain() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the drop buffer is a Full-tier thing");
        return;
    }
    let world = empty_scene(Vec3::ZERO);
    let height = |renderer: &mut Renderer, kind, tick| {
        renderer.set_precipitation(Some(PrecipitationFrame { kind, ..rain(tick) }));
        renderer.render_world(&world).unwrap();
        let drops = renderer.precipitation_drops();
        drops[0].position_radius[1]
    };
    // A second of falling, from the same tick zero: rain has dropped nine metres and snow one.
    let rain_start = height(&mut renderer, PrecipitationKind::Rain, 0);
    let rain_later = height(&mut renderer, PrecipitationKind::Rain, 60);
    let snow_start = height(&mut renderer, PrecipitationKind::Snow, 0);
    let snow_later = height(&mut renderer, PrecipitationKind::Snow, 60);
    assert!(
        (rain_start - rain_later - RAIN_FALL_SPEED).abs() < 0.2,
        "rain fell {} m in a second",
        rain_start - rain_later
    );
    let snow_fall = snow_start - snow_later;
    assert!(
        snow_fall > 0.5 && snow_fall < 2.0,
        "snow fell {snow_fall} m in a second, flutter and all"
    );
}

/// Phase 53c: sleet, hail, dust and ash each draw a picture of their own, on both tiers, and
/// each is the same picture twice for the same tick.
#[test]
fn every_kind_draws_its_own_field() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut pictures: Vec<(PrecipitationKind, Vec<u8>)> = Vec::new();
        for kind in PrecipitationKind::ALL {
            let frame = PrecipitationFrame {
                kind,
                intensity: 1.0,
                wind: Vec3::new(6.0, 0.0, 2.0),
                ..rain(240)
            };
            renderer.set_precipitation(Some(frame));
            renderer.render_world(&world).unwrap();
            let first = renderer.read_pixels().unwrap();
            renderer.render_world(&world).unwrap();
            let again = renderer.read_pixels().unwrap();
            assert_eq!(
                first.rgba8, again.rgba8,
                "{kind:?} draws the same tick the same way on {tier:?}"
            );
            save(&first, &format!("precipitation_{kind:?}_{tier:?}.png"));
            for (other, picture) in &pictures {
                assert_ne!(
                    &first.rgba8, picture,
                    "{kind:?} and {other:?} draw alike on {tier:?}"
                );
            }
            pictures.push((kind, first.rgba8));
        }
    }
    renderer.set_precipitation(None);
}

/// Phase 53c, the Full tier: hailstones over the floor bounce, so the drop buffer holds stones
/// alive within the bounce's height above the floor, which no raindrop ever is once it lands.
#[test]
fn hail_bounces_off_the_floor() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: the drop buffer is a Full-tier thing");
        return;
    }
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    let rising = |renderer: &mut Renderer, kind| {
        let frame = PrecipitationFrame {
            kind,
            intensity: 1.0,
            ..rain(600)
        };
        renderer.set_precipitation(Some(frame));
        renderer.render_world(&world).unwrap();
        renderer.render_world(&world).unwrap();
        renderer
            .precipitation_drops()
            .iter()
            .filter(|d| d.position_radius[3] > 0.0 && d.velocity_fall[1] > 0.0)
            .count()
    };
    let stones = rising(&mut renderer, PrecipitationKind::Hail);
    let drops = rising(&mut renderer, PrecipitationKind::Rain);
    assert_eq!(drops, 0, "nothing rises in the rain");
    assert!(stones > 0, "hailstones rise off the floor they struck");
    renderer.set_precipitation(None);
}

/// The `RainOcclusion` debug view shows the map, and is blank without precipitation.
#[test]
fn the_debug_view_shows_the_occlusion_map() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = boxed_scene(&mut renderer, Vec3::ZERO);
    assert!(
        DebugView::ALL.contains(&DebugView::RainOcclusion),
        "the view should be in the list the editor offers"
    );
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_debug_view(DebugView::RainOcclusion);
        renderer.set_precipitation(None);
        renderer.render_world(&world).unwrap();
        let dry = renderer.read_pixels().unwrap();
        renderer.set_precipitation(Some(rain(90)));
        renderer.render_world(&world).unwrap();
        let wet = renderer.read_pixels().unwrap();
        save(&wet, &format!("precipitation_occlusion_{tier:?}.png"));
        assert_ne!(
            dry.rgba8, wet.rgba8,
            "the view should show the map once there is one, on {tier:?}"
        );
        // The floor is under the whole map, so most of the square is a shade of grey rather
        // than the blue that means nothing was drawn.
        let grey = wet
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] == p[1] && p[1] == p[2] && p[0] > 0)
            .count();
        assert!(
            grey > (WIDTH * HEIGHT / 4) as usize,
            "{grey} of {} pixels show a height on {tier:?}",
            WIDTH * HEIGHT
        );
        renderer.set_debug_view(DebugView::None);
    }
}

/// What the field costs at 1080p, reported rather than asserted.
///
/// Run with `cargo test -p ackee_render --test precipitation -- --ignored --nocapture
/// precipitation_costs`. Ignored by default because a timing is about the machine it ran on
/// and CI's is not the one the budget in `docs/perf.md` is quoted for.
#[test]
#[ignore = "a measurement, not a check"]
fn precipitation_costs_what_the_budget_says() {
    let Some(mut renderer) = pollster::block_on(Renderer::headless(1920, 1080)).ok() else {
        eprintln!("skipping: no adapter");
        return;
    };
    if renderer.info().tier != Tier::Full || !renderer.gpu_timing_supported() {
        eprintln!("skipping: the Full tier with timestamp queries is what is being measured");
        return;
    }
    let full = PrecipitationFrame {
        intensity: 1.0,
        ..rain(0)
    };
    // Open ground first (every drop alive and drawn, which is the worst the draw ever has),
    // then the boxed scene (half the field under a roof, which is what the occlusion map costs
    // and saves).
    for (name, world) in [
        ("open", empty_scene(Vec3::ZERO)),
        ("boxed", boxed_scene(&mut renderer, Vec3::ZERO)),
    ] {
        ackee_core::profile::set_enabled(true);
        ackee_core::profile::clear();
        for tick in 0..40u64 {
            ackee_core::profile::begin_frame(tick);
            renderer.set_precipitation(Some(PrecipitationFrame { tick, ..full }));
            renderer.render_world(&world).unwrap();
            renderer.read_pixels().unwrap();
            ackee_core::profile::end_frame();
        }
        let frames = ackee_core::profile::frames();
        ackee_core::profile::set_enabled(false);
        let alive = renderer.precipitation_counters().alive;
        println!("{name}: {} drops, {alive} of them drawn", full.drops(true));
        for pass in [
            "GPU rain occlusion",
            "GPU precipitation",
            "GPU precipitation draw",
        ] {
            let times: Vec<f64> = frames
                .iter()
                .flat_map(|f| f.scopes.iter())
                .filter(|s| s.thread == ackee_core::profile::GPU_THREAD && s.name == pass)
                .map(|s| s.duration.as_secs_f64() * 1000.0)
                .collect();
            let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
            let worst = times.iter().copied().fold(0.0, f64::max);
            println!(
                "  {pass}: {} samples, mean {mean:.3} ms, worst {worst:.3} ms",
                times.len()
            );
        }
    }
}
