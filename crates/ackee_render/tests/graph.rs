//! The frame graph's resources, capability tiers, and reloading shaders from disk.
//!
//! Skips when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::shader::{BUILTIN_SHADERS, ShaderSources};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A lit, shadowed cube on a floor.
fn scene(renderer: &mut Renderer) -> World {
    let cube = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(10.0, 1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(3.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ackee_asset::ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The tiers render the same frame with reflections off. They no longer do with them on:
/// Phase 13's screen-space trace and Phase 16's traced one are both the Full tier's, and a
/// Downlevel GPU keeps the reflection probes and the sky. The scene here asks for neither.
#[test]
fn the_tiers_render_the_same_frame_with_reflections_off() {
    let Some(mut renderer) = headless_renderer(96, 64) else {
        return;
    };
    let world = scene(&mut renderer);
    assert!(
        renderer.post_settings().reflections.is_none(),
        "the default settings have no reflections"
    );
    let detected = renderer.info().tier;
    let before = render(&mut renderer, &world);
    renderer.set_tier(Tier::Downlevel).unwrap();
    assert_eq!(renderer.info().tier, Tier::Downlevel);
    assert!(!renderer.caps().compute_shaders && !renderer.caps().storage_buffers);
    assert!(
        !renderer.caps().ray_query,
        "ray queries are an axis on top of Full and go with it"
    );
    assert_eq!(render(&mut renderer, &world).rgba8, before.rgba8);
    if detected == Tier::Full {
        renderer.set_tier(Tier::Full).unwrap();
        assert_eq!(renderer.info().tier, Tier::Full);
    } else {
        assert!(renderer.set_tier(Tier::Full).is_err());
    }
}

#[test]
fn frames_read_back_the_same_without_blocking() {
    let Some(mut renderer) = headless_renderer(80, 48) else {
        return;
    };
    let world = scene(&mut renderer);
    let blocking = render(&mut renderer, &world);
    // Poll the readback the way a frame loop would, then as a future.
    let mut readback = std::pin::pin!(renderer.read_pixels_async().unwrap());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    let mut polls = 0;
    let image = loop {
        polls += 1;
        if let std::task::Poll::Ready(image) = readback.as_mut().poll(&mut context) {
            break image.unwrap();
        }
        assert!(polls < 10_000, "the readback never finished");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(image.rgba8, blocking.rgba8);
    let awaited = pollster::block_on(renderer.read_pixels_async().unwrap()).unwrap();
    assert_eq!(awaited.rgba8, blocking.rgba8);
}

#[test]
fn transient_textures_are_reused_and_dropped_after_resizes() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let world = scene(&mut renderer);
    for _ in 0..3 {
        render(&mut renderer, &world);
    }
    assert_eq!(
        renderer.pooled_textures(),
        1,
        "one depth buffer, reused every frame"
    );
    renderer.resize(80, 48);
    render(&mut renderer, &world);
    assert_eq!(
        renderer.pooled_textures(),
        2,
        "the old size is kept for a while"
    );
    for _ in 0..70 {
        render(&mut renderer, &world);
    }
    assert_eq!(renderer.pooled_textures(), 1, "and then dropped");
}

fn shader_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/shaders")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in BUILTIN_SHADERS {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

/// Replaces text in a shader file and moves its modification time forward by `later`, so
/// polling notices even on file systems with coarse timestamps.
fn edit(path: &Path, from: &str, to: &str, later: Duration) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from}");
    std::fs::write(path, text.replace(from, to)).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + later).unwrap();
}

#[test]
fn shaders_reload_from_disk_and_bad_edits_keep_the_old_shaders() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let world = scene(&mut renderer);
    let builtin = render(&mut renderer, &world);
    let dir = shader_dir("reload");
    renderer
        .set_shader_sources(ShaderSources::Directory(dir.clone()))
        .unwrap();
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        builtin.rgba8,
        "same files, same frame"
    );
    assert!(!renderer.poll_shader_changes(), "nothing changed yet");

    // Make every lit surface pure green (in the shading `forward.wgsl` includes); the next poll
    // picks it up.
    let forward = dir.join("forward.wgsl");
    let shading = dir.join("common/forward_shading.wgsl");
    edit(
        &shading,
        "var color = direct * PI + ambient + material_emissive_factor() * emissive_map;",
        "var color = vec3<f32>(0.0, 0.5, 0.0);",
        Duration::from_secs(2),
    );
    assert!(renderer.poll_shader_changes());
    let green = render(&mut renderer, &world);
    let center = green.pixel(32, 32);
    assert!(
        center[1] > 100 && center[0] < 30 && center[2] < 30,
        "{center:?}"
    );

    // A WGSL error is reported and rendering keeps the green shader.
    edit(
        &shading,
        "var color = vec3<f32>(0.0, 0.5, 0.0);",
        "var color = oops;",
        Duration::from_secs(4),
    );
    assert!(renderer.poll_shader_changes());
    assert!(renderer.reload_shaders().is_err());
    assert_eq!(render(&mut renderer, &world).rgba8, green.rgba8);

    // So does a preprocessor error, with its file and line.
    edit(
        &forward,
        "#include \"common/object.wgsl\"",
        "#include \"common/missing.wgsl\"",
        Duration::from_secs(6),
    );
    let error = renderer.reload_shaders().unwrap_err();
    let (_, builtin_forward) = BUILTIN_SHADERS
        .iter()
        .find(|(file, _)| *file == "forward.wgsl")
        .unwrap();
    let line = builtin_forward
        .lines()
        .position(|l| l == "#include \"common/object.wgsl\"")
        .unwrap()
        + 1;
    assert!(
        error.starts_with(&format!(
            "forward.wgsl:{line}: no shader named `common/missing.wgsl`"
        )),
        "{error}"
    );
    assert_eq!(render(&mut renderer, &world).rgba8, green.rgba8);

    // Back to the built-in shaders.
    renderer.set_shader_sources(ShaderSources::Builtin).unwrap();
    assert_eq!(render(&mut renderer, &world).rgba8, builtin.rgba8);
}
