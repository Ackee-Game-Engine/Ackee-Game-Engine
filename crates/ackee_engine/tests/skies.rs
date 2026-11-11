//! The sky from gameplay and the render volumes (Phase 50d and 50h), and the scene's sun light
//! following it (50b).
//!
//! The audit found three faults these hold the engine to: a finished blend made a volume's sky
//! the scene's own, so leaving the volume never blended back; `sky_exposure` after a gameplay
//! blend re-applied the profile and cancelled the blend; and nothing at run time moved or
//! re-lit the sun light. The first tests run without a GPU (a headless world reads only what
//! a sky does to the sun light); the last draws a blend's frames and requires the same bytes
//! across runs and thread counts.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::game::{SceneEnvironment, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{DirectionalLight, RenderError};
use ackee_engine::scene::format::SceneFile;
use ackee_engine::sky::{CurrentSky, SkyBlend};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/engine/skies")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("skies")).unwrap();
    dir
}

/// A small equirectangular HDRI, one colour above the horizon and another below.
fn write_hdr(path: &Path, above: [f32; 3], below: [f32; 3]) {
    let (width, height) = (32u32, 16u32);
    let pixels: Vec<image::Rgb<f32>> = (0..width * height)
        .map(|i| match i / width < height / 2 {
            true => image::Rgb(above),
            false => image::Rgb(below),
        })
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    image::codecs::hdr::HdrEncoder::new(file)
        .encode(&pixels, width as usize, height as usize)
        .unwrap();
}

/// A sky asset over `image`, small enough to cook in moments, with `extra` settings.
fn write_sky(dir: &Path, name: &str, image: &str, extra: &str) {
    std::fs::write(
        dir.join("skies").join(name),
        format!(
            "(image: \"{image}\", backdrop_size: 16, specular_size: 8, specular_mips: 3, \
             samples: 8, rotation: 0.001, {extra})"
        ),
    )
    .unwrap();
}

/// The skies the tests use: three plain ones and two with a given sun.
fn write_skies(dir: &Path) {
    write_hdr(&dir.join("skies/day.hdr"), [1.0, 1.0, 1.2], [0.2, 0.2, 0.2]);
    write_hdr(
        &dir.join("skies/dusk.hdr"),
        [1.0, 0.5, 0.3],
        [0.1, 0.1, 0.1],
    );
    write_sky(dir, "a.sky.ron", "day.hdr", "");
    write_sky(dir, "b.sky.ron", "dusk.hdr", "");
    write_sky(dir, "c.sky.ron", "day.hdr", "tint: (1.0, 0.9, 0.8)");
    write_sky(
        dir,
        "east.sky.ron",
        "day.hdr",
        "exposure: Ev(2.0), sun: Manual(direction: (1.0, 1.0, 0.0), color: (1.0, 0.9, 0.8), \
         illuminance: 80000.0)",
    );
    write_sky(
        dir,
        "north.sky.ron",
        "dusk.hdr",
        "sun: Manual(direction: (0.0, 0.5, -0.866), color: (1.0, 0.6, 0.3), \
         illuminance: 20000.0)",
    );
}

/// A scene under `skybox`, with a sun light and a camera at `camera`, and `extra` entities.
fn load(world: &mut World, dir: &Path, environment: &str, camera: [f32; 3], extra: &str) {
    clear_scene(world);
    let [x, y, z] = camera;
    let text = format!(
        r#"(
    environment: ({environment}),
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: ({x}, {y}, {z})),
            camera: Some(()),
        ),
        (
            name: Some("Sun"),
            transform: (rotation: (-45.0, 0.0, 0.0)),
            directional_light: Some((intensity: 3.0, sun: true)),
        ),
        {extra}
    ],
)"#
    );
    let path = dir.join("level.ron");
    let file = SceneFile::parse(&text, &path).expect("the scene parses");
    spawn_scene(world, &file, dir).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(world);
}

fn world(dir: &Path) -> World {
    let mut world = World::new();
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.to_path_buf(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    world.insert_resource(Time::default());
    world
}

/// A frame of the parts of the schedule the sky is in: the volumes, then the blend.
fn frame(world: &mut World, seconds: f32) {
    world
        .resource_mut::<Time>()
        .unwrap()
        .update_with_delta(Duration::from_secs_f32(seconds));
    ackee_engine::scene::hierarchy::propagate_transforms(world);
    ackee_engine::render_volumes::update_render_volumes(world);
    ackee_engine::sky::update_sky(world);
}

fn current(world: &World) -> Option<String> {
    world
        .resource::<CurrentSky>()
        .and_then(|c| c.0.path.clone())
}

fn scene_sky(world: &World) -> Option<String> {
    world
        .resource::<SceneEnvironment>()
        .and_then(|e| e.0.skybox.clone())
}

fn move_camera(world: &mut World, to: Vec3) {
    let camera = world
        .query_ref::<(Entity, &Camera)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    world.get_mut::<Transform>(camera).unwrap().translation = to;
}

#[test]
fn leaving_a_volume_blends_back_to_the_scenes_own_sky() {
    let dir = scratch("volume");
    write_skies(&dir);
    let mut world = world(&dir);
    let volume = r#"(
            name: Some("Cave"),
            transform: (translation: (0.0, 0.0, 0.0)),
            render_volume: Some((
                shape: Box(size: (10.0, 10.0, 10.0)),
                blend: 0.0,
                overrides: (sky: Some("skies/b.sky.ron")),
            )),
        ),"#;
    load(
        &mut world,
        &dir,
        r#"skybox: Some("skies/a.sky.ron")"#,
        [0.0, 1.0, 0.0],
        volume,
    );
    assert_eq!(current(&world).as_deref(), Some("skies/a.sky.ron"));

    // Inside: the volume's sky arrives over its two seconds...
    frame(&mut world, 0.1);
    assert!(
        world.resource::<SkyBlend>().is_some(),
        "a blend to the volume's sky"
    );
    for _ in 0..25 {
        frame(&mut world, 0.1);
    }
    assert_eq!(current(&world).as_deref(), Some("skies/b.sky.ron"));
    // ...and the scene's own sky is still its own.
    assert_eq!(scene_sky(&world).as_deref(), Some("skies/a.sky.ron"));

    // Outside: back to it.
    move_camera(&mut world, Vec3::new(50.0, 1.0, 0.0));
    frame(&mut world, 0.1);
    assert_eq!(
        world
            .resource::<SkyBlend>()
            .map(|b| b.heading().path.clone()),
        Some(Some("skies/a.sky.ron".to_owned())),
        "leaving blends back"
    );
    for _ in 0..25 {
        frame(&mut world, 0.1);
    }
    assert_eq!(current(&world).as_deref(), Some("skies/a.sky.ron"));

    // In and straight out again: the blend turns round where it stands, not from the end.
    move_camera(&mut world, Vec3::new(0.0, 1.0, 0.0));
    for _ in 0..5 {
        frame(&mut world, 0.1);
    }
    let weight = world.resource::<SkyBlend>().unwrap().weight();
    move_camera(&mut world, Vec3::new(50.0, 1.0, 0.0));
    frame(&mut world, 0.0);
    let turned = world.resource::<SkyBlend>().unwrap();
    assert!(
        (turned.weight() - weight).abs() < 1e-6,
        "{} {weight}",
        turned.weight()
    );
    assert_eq!(turned.heading().path.as_deref(), Some("skies/a.sky.ron"));
}

#[test]
fn a_gameplay_blend_is_the_scenes_sky_and_survives_an_exposure_change() {
    let dir = scratch("gameplay");
    write_skies(&dir);
    let mut world = world(&dir);
    load(
        &mut world,
        &dir,
        r#"skybox: Some("skies/a.sky.ron")"#,
        [0.0, 1.0, 0.0],
        "",
    );
    frame(&mut world, 0.1);

    ackee_engine::sky::sky_blend(&mut world, Some("skies/c.sky.ron"), 3.0).unwrap();
    assert_eq!(
        scene_sky(&world).as_deref(),
        Some("skies/c.sky.ron"),
        "saved with it"
    );
    for _ in 0..5 {
        frame(&mut world, 0.1);
    }
    // The audit's case: an exposure change re-applies the profile, whose sky is the scene's,
    // which gameplay made the one it is going to -- so the blend goes on.
    ackee_engine::sky::sky_exposure(&mut world, 1.0);
    for _ in 0..5 {
        frame(&mut world, 0.1);
    }
    let blend = world.resource::<SkyBlend>().expect("still blending");
    assert_eq!(blend.heading().path.as_deref(), Some("skies/c.sky.ron"));
    assert!(blend.weight() > 0.3, "{}", blend.weight());
    for _ in 0..30 {
        frame(&mut world, 0.1);
    }
    assert_eq!(current(&world).as_deref(), Some("skies/c.sky.ron"));
    // And `sky_set` at once.
    ackee_engine::sky::sky_set(&mut world, Some("skies/b.sky.ron")).unwrap();
    assert_eq!(current(&world).as_deref(), Some("skies/b.sky.ron"));
    assert_eq!(scene_sky(&world).as_deref(), Some("skies/b.sky.ron"));
    ackee_engine::sky::sky_set(&mut world, None).unwrap();
    assert_eq!(current(&world), None);
}

/// The scene's sun light: where it shines towards, its colour and its intensity.
fn sun(world: &World) -> (Vec3, [f32; 3], f32) {
    let (transform, light) = world
        .query_ref::<(&Transform, &DirectionalLight)>()
        .find(|(_, light)| light.sun)
        .unwrap();
    (
        transform.rotation * Vec3::NEG_Z,
        light.color,
        light.intensity,
    )
}

#[test]
fn the_sun_light_follows_a_sky_set_blended_and_turned_at_run_time() {
    let dir = scratch("sun");
    write_skies(&dir);
    let mut world = world(&dir);
    load(
        &mut world,
        &dir,
        r#"skybox: Some("skies/a.sky.ron")"#,
        [0.0, 1.0, 0.0],
        "",
    );
    frame(&mut world, 0.1);
    let authored = sun(&world);

    // A sky with a given sun: the light shines from it, in kilolux whatever the sky's EV
    // (the audit's second fault: 80,000 lux with Ev(2) was 80,000 klx).
    ackee_engine::sky::sky_set(&mut world, Some("skies/east.sky.ron")).unwrap();
    let (towards, colour, intensity) = sun(&world);
    let east = Vec3::new(1.0, 1.0, 0.0).normalize();
    assert!(towards.dot(-east) > 0.9999, "{towards}");
    assert!((intensity - 80.0).abs() < 1e-3, "{intensity} klx");
    assert!(colour[0] > colour[2]);

    // Turned with the sky.
    ackee_engine::sky::sky_rotation(&mut world, 90.0);
    let (turned, ..) = sun(&world);
    let expected = Quat::from_rotation_y(-90f32.to_radians()) * east;
    assert!(
        turned.dot(-expected) > 0.9999,
        "{turned} against {expected}"
    );
    ackee_engine::sky::sky_rotation(&mut world, 0.0);

    // Through a blend to another sun, half way between, then there.
    ackee_engine::sky::sky_blend(&mut world, Some("skies/north.sky.ron"), 2.0).unwrap();
    for _ in 0..10 {
        frame(&mut world, 0.1);
    }
    let (_, _, half) = sun(&world);
    assert!(
        (half - 50.0).abs() < 1.0,
        "half way between 80 and 20 klx: {half}"
    );
    for _ in 0..11 {
        frame(&mut world, 0.1);
    }
    let (towards, _, intensity) = sun(&world);
    let north = Vec3::new(0.0, 0.5, -0.866).normalize();
    assert!(towards.dot(-north) > 0.9999, "{towards}");
    assert!((intensity - 20.0).abs() < 1e-3);

    // A plain sky leaves the light as the last sky left it.
    ackee_engine::sky::sky_set(&mut world, Some("skies/a.sky.ron")).unwrap();
    assert_eq!(sun(&world).2, intensity);
    let _ = authored;
}

#[test]
fn a_scene_with_weather_keeps_the_clocks_sun_direction() {
    let dir = scratch("weather");
    write_skies(&dir);
    let mut world = world(&dir);
    load(
        &mut world,
        &dir,
        r#"skybox: Some("skies/a.sky.ron"), weather: Some((time_of_day: 10.0))"#,
        [0.0, 1.0, 0.0],
        "",
    );
    frame(&mut world, 0.1);
    let (before, ..) = sun(&world);
    ackee_engine::sky::sky_set(&mut world, Some("skies/east.sky.ron")).unwrap();
    let (after, _, intensity) = sun(&world);
    assert!(
        after.dot(before) > 0.9999,
        "the clock owns where the sun is"
    );
    assert!(
        (intensity - 80.0).abs() < 1e-3,
        "the sky owns how bright it is"
    );
}

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(48, 32)) {
        Ok(mut renderer) => {
            renderer.set_post_settings(ackee_engine::render::PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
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

/// A blend's frames, each as an FNV-1a hash of its bytes, from a world with a renderer.
fn blend_frames(dir: &Path) -> Option<Vec<u64>> {
    let renderer = headless_renderer()?;
    let mut world = world(dir);
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let floor = r#"(
            name: Some("Floor"),
            transform: (scale: (40.0, 1.0, 40.0)),
            mesh: Some(Plane(uv_repeat: 1.0)),
        ),"#;
    load(
        &mut world,
        dir,
        r#"skybox: Some("skies/a.sky.ron")"#,
        [0.0, 2.0, 6.0],
        floor,
    );
    ackee_engine::sky::sky_blend(&mut world, Some("skies/north.sky.ron"), 1.0).unwrap();
    let mut hashes = Vec::new();
    for _ in 0..12 {
        frame(&mut world, 0.1);
        // The renderer is the world's: taken out to draw the world, and put back.
        let mut renderer = world.remove_resource::<Renderer>().unwrap();
        renderer.render_world(&world).ok()?;
        let pixels = renderer.read_pixels().ok()?;
        world.insert_resource(renderer);
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in pixels.rgba8 {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        hashes.push(hash);
    }
    Some(hashes)
}

#[test]
fn a_blends_frames_are_the_same_bytes_across_runs_and_thread_counts() {
    let dir = scratch("frames");
    write_skies(&dir);
    let Some(first) = blend_frames(&dir) else {
        return;
    };
    assert_eq!(first.len(), 12);
    assert!(
        first.windows(2).any(|w| w[0] != w[1]),
        "the frames change as the blend goes"
    );
    // The same again in a process with one worker and with four: `ackee_core::tasks` reads
    // `ACKEE_THREADS` once per process, so the test binary runs itself.
    if std::env::var_os("ACKEE_SKY_CHILD").is_some() {
        println!("SKY {first:?}");
        return;
    }
    assert_eq!(
        blend_frames(&dir),
        Some(first.clone()),
        "twice in one process"
    );
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "a_blends_frames_are_the_same_bytes_across_runs_and_thread_counts",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_SKY_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("SKY "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("SKY ").trim(),
            format!("{first:?}"),
            "with ACKEE_THREADS={threads}:\n{text}"
        );
    }
}

#[test]
fn a_scenes_reflection_probe_is_captured_into_its_file() {
    // `ackee bake --reflections` (Phase 50f): the probe's surroundings drawn into a cube and
    // written where it says, and a scene that loads it gives the cube to its renderer.
    let dir = scratch("capture");
    write_skies(&dir);
    let scene = r#"(
    environment: (skybox: Some("skies/day.hdr")),
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (
            name: Some("Probe"),
            transform: (translation: (0.0, 2.0, 0.0)),
            reflection_probe: Some((size: (8.0, 4.0, 8.0), captured: Some("reflections/hall.reflection"))),
        ),
    ],
)"#;
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    let captured =
        match ackee_engine::reflection_capture::capture_scene_file(&dir.join("level.ron")) {
            Ok(captured) => captured,
            Err(error)
                if error.contains("needs a GPU")
                    && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping: {error}");
                return;
            }
            Err(error) => panic!("{error}"),
        };
    assert_eq!(captured.len(), 1);
    let file = dir.join("reflections/hall.reflection");
    assert_eq!(captured[0].path, file);
    assert_eq!(captured[0].position, Vec3::new(0.0, 2.0, 0.0));
    // A cooked environment: the sky seen from inside an empty scene, bright above and dark
    // below, as the HDRI is.
    let environment = ackee_engine::asset::load_environment(&file).unwrap();
    let up = environment.irradiance(Vec3::Y);
    let down = environment.irradiance(Vec3::NEG_Y);
    assert!(up.x > down.x * 2.0, "{up} {down}");
}

/// Phase 57f: a captured probe's prefilter runs as a tool job. On the GPU (Phase 57c's GGX
/// prefilter and SH projection) it is held to the CPU's within the sky's tolerances, so
/// `--gpu --verify` captures a scene to the same file bytes as the CPU, and `auto` keeps the
/// CPU. Prints both prefilters' times.
#[test]
fn a_captured_probe_prefilters_on_the_gpu_within_tolerance() {
    use ackee_engine::asset::environment::CubeMap;
    use ackee_engine::reflection_capture::{CAPTURE_SIZE, prefilter_capture_on};
    use ackee_gpu_jobs::ToolDevice;
    let Some(jobs) = ackee_gpu_jobs::GpuJobs::for_tests() else {
        return;
    };
    if jobs.compiles_with_fxc() {
        eprintln!("skipped: the prefilter's kernels need DXC on Direct3D 12");
        return;
    }
    drop(jobs);
    // A room: a bright window on +X, a warm floor, dim walls.
    let cube = CubeMap::from_fn(CAPTURE_SIZE, |d| {
        if d.x > 0.8 && d.y.abs() < 0.3 {
            Vec3::new(40.0, 38.0, 35.0)
        } else if d.y < -0.5 {
            Vec3::new(0.6, 0.4, 0.25)
        } else {
            Vec3::splat(0.08 + 0.05 * d.z)
        }
    });
    // Built once before timing.
    prefilter_capture_on(&CubeMap::from_fn(4, |_| Vec3::ONE), ToolDevice::Gpu, false).unwrap();
    let started = std::time::Instant::now();
    let (cpu, ran) = prefilter_capture_on(&cube, ToolDevice::Cpu, false).unwrap();
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(!ran.on_gpu());
    let started = std::time::Instant::now();
    let (gpu, ran) = prefilter_capture_on(&cube, ToolDevice::Gpu, false).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(ran.on_gpu());
    let (seams, worst) =
        ackee_engine::reflection_capture::capture_held_to(&gpu.specular, &cpu.specular).unwrap();
    let sh = ackee_engine::asset::gpu_sky::sh_difference(&gpu.irradiance, &cpu.irradiance);
    eprintln!(
        "a captured probe's prefilter ({CAPTURE_SIZE} a face): CPU {cpu_ms:.0} ms, GPU \
         {gpu_ms:.0} ms; {seams} seam texels, the furthest {worst:e} of the brightest; SH \
         within {sh:e}"
    );
    let (verified, ran) = prefilter_capture_on(&cube, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(verified, cpu, "verify returns the CPU's");
    let (_, ran) = prefilter_capture_on(&cube, ToolDevice::Auto, false).unwrap();
    assert!(!ran.on_gpu(), "auto keeps the CPU");

    // A whole capture with --gpu --verify writes the CPU's bytes.
    let dir = scratch("capture-gpu");
    write_skies(&dir);
    let scene = r#"(
    environment: (skybox: Some("skies/day.hdr")),
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (
            name: Some("Probe"),
            transform: (translation: (0.0, 2.0, 0.0)),
            reflection_probe: Some((size: (8.0, 4.0, 8.0), captured: Some("reflections/hall.reflection"))),
        ),
    ],
)"#;
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    let file = dir.join("reflections/hall.reflection");
    let mut written = Vec::new();
    for (device, verify) in [(ToolDevice::Cpu, false), (ToolDevice::Gpu, true)] {
        match ackee_engine::reflection_capture::capture_scene_file_on(
            &dir.join("level.ron"),
            device,
            verify,
        ) {
            Ok(_) => written.push(std::fs::read(&file).unwrap()),
            Err(error)
                if error.contains("needs a GPU")
                    && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping: {error}");
                return;
            }
            Err(error) => panic!("{error}"),
        }
    }
    assert!(
        written[0] == written[1],
        "--gpu --verify wrote the CPU's bytes"
    );
}
