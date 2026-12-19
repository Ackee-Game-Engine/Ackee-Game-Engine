//! Hardware ray tracing: the capability, the acceleration structures and the traced
//! reflections.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. Tests that need ray queries skip on a GPU without them — in wgpu 30 that is
//! everything but the Vulkan backend — and say so, since the fallback paths they compare
//! against are tested elsewhere.
#![expect(
    unsafe_code,
    reason = "a test sets an environment variable the renderer reads"
)]

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, ReflectionMode,
    Reflections, RenderCaps, RenderError, Renderer,
};
use ackee_scene::Transform;
use wgpu::util::DeviceExt;

const WIDTH: u32 = 192;
const HEIGHT: u32 = 144;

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

/// A renderer whose device traces, or `None` with a message when this GPU can't.
fn traced_renderer(width: u32, height: u32) -> Option<Renderer> {
    let renderer = headless_renderer(width, height)?;
    if !renderer.caps().ray_query {
        eprintln!(
            "skipping ray-tracing test: {} on {} has no ray queries",
            renderer.info().adapter_name,
            renderer.info().backend
        );
        return None;
    }
    Some(renderer)
}

/// The capability is an axis on top of Full, never a tier of its own, and the shader define
/// follows it.
#[test]
fn the_capability_is_reported_and_can_be_turned_off() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let caps = *renderer.caps();
    assert_eq!(
        caps.ray_query,
        renderer.info().ray_query,
        "the info and the caps agree"
    );
    if !caps.ray_query {
        // Nothing to turn off, and asking for it says why rather than pretending.
        assert!(renderer.set_ray_tracing(true).is_err());
        return;
    }
    assert_eq!(caps.tier, ackee_render::Tier::Full, "ray queries need Full");
    assert!(
        caps.bindless_materials,
        "a traced hit reads its material through the bindless table"
    );

    // The switch is on top of the capability: the device still has ray queries, frames just
    // stop using them.
    renderer.set_ray_tracing(false).unwrap();
    assert!(!renderer.ray_tracing() && !renderer.info().ray_query);
    assert!(renderer.caps().ray_query, "the device has not changed");
    renderer.set_ray_tracing(true).unwrap();
    assert!(renderer.ray_tracing());

    // Forcing the Downlevel tier takes ray queries with it; coming back restores them.
    renderer.set_tier(ackee_render::Tier::Downlevel).unwrap();
    assert!(!renderer.caps().ray_query && !renderer.ray_tracing());
    renderer.set_tier(ackee_render::Tier::Full).unwrap();
    assert!(renderer.caps().ray_query && renderer.ray_tracing());
}

/// The smoke test the phase rests on: one triangle in a BLAS, one instance in a TLAS, and a
/// compute shader that traces a ray at it and writes back the distance it travelled. If this
/// passes, the device, the limits, the `enable` directive and the binding type all line up.
#[test]
fn a_compute_shader_traces_one_ray_at_one_triangle() {
    let Some(renderer) = traced_renderer(64, 64) else {
        return;
    };
    let device = renderer.device();
    let queue = renderer.queue();

    // A triangle in the z = 2 plane, big enough that a ray down -Z from the origin lands well
    // inside it.
    let vertices: [[f32; 3]; 3] = [[-1.0, -1.0, -2.0], [1.0, -1.0, -2.0], [0.0, 1.5, -2.0]];
    let indices: [u32; 3] = [0, 1, 2];
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ray smoke vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::BLAS_INPUT,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ray smoke indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::BLAS_INPUT,
    });
    let size = wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: vertices.len() as u32,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(indices.len() as u32),
        flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
    };
    let blas = device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("ray smoke blas"),
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles {
            descriptors: vec![size.clone()],
        },
    );
    let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("ray smoke tlas"),
        max_instances: 1,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    });
    #[rustfmt::skip]
    let identity: [f32; 12] = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
    ];
    tlas[0] = Some(wgpu::TlasInstance::new(&blas, identity, 7, 0xff));

    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray smoke output"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray smoke readback"),
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    // The `enable` is written where the source asks for it; the engine's preprocessor hoists
    // it, but this shader is handed to wgpu as it stands, so it sits at the top here.
    let source = r"
enable wgpu_ray_query;

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read_write> out: vec4<f32>;

@compute @workgroup_size(1)
fn cs_main() {
    var rq: ray_query;
    rayQueryInitialize(&rq, scene, RayDesc(0u, 0xffu, 0.01, 100.0, vec3<f32>(0.0), vec3<f32>(0.0, 0.0, -1.0)));
    rayQueryProceed(&rq);
    let hit = rayQueryGetCommittedIntersection(&rq);
    out = vec4<f32>(f32(hit.kind), hit.t, f32(hit.instance_custom_data), f32(hit.primitive_index));
}
";
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ray smoke"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ray smoke layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ray smoke"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("ray smoke"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.build_acceleration_structures(
        [&wgpu::BlasBuildEntry {
            blas: &blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                size: &size,
                vertex_buffer: &vertex_buffer,
                first_vertex: 0,
                vertex_stride: 12,
                index_buffer: Some(&index_buffer),
                first_index: Some(0),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        }],
        [&tlas],
    );
    // The bind group is made after the build, so the TLAS it names has been built.
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ray smoke"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: tlas.as_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 16);
    queue.submit([encoder.finish()]);

    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let hit: [f32; 4] = *bytemuck::from_bytes(&readback.get_mapped_range(..).unwrap());
    readback.unmap();

    assert_eq!(hit[0], 1.0, "the ray committed a triangle hit");
    assert!(
        (hit[1] - 2.0).abs() < 1e-4,
        "the triangle is 2 m down -Z, the ray reports {}",
        hit[1]
    );
    assert_eq!(hit[2], 7.0, "the instance's custom data comes back");
    assert_eq!(hit[3], 0.0, "the one triangle is primitive 0");
}

/// `ACKEE_RAY_TRACING=off` is what the tests and the parity harness use to take the fallback
/// on a GPU that traces. It is read when the renderer is built, so this checks the reading
/// rather than a second renderer's capabilities.
#[test]
fn the_environment_variable_forces_the_fallback() {
    // SAFETY: this test reads the variable it sets and no other test in this file reads it;
    // Rust's test harness runs the file's tests on threads of one process, so the variable is
    // set and cleared around a call that touches nothing else.
    let read_with = |value: Option<&str>| unsafe {
        match value {
            Some(value) => std::env::set_var("ACKEE_RAY_TRACING", value),
            None => std::env::remove_var("ACKEE_RAY_TRACING"),
        }
        let forced = RenderCaps::ray_tracing_forced_off();
        std::env::remove_var("ACKEE_RAY_TRACING");
        forced
    };
    assert!(read_with(Some("off")));
    assert!(read_with(Some("OFF")));
    assert!(read_with(Some("0")));
    assert!(read_with(Some("false")));
    assert!(!read_with(Some("on")));
    assert!(!read_with(Some("1")));
    assert!(!read_with(None));
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn traced(on: bool) -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        reflections: on.then(|| Reflections {
            mode: ReflectionMode::RayTraced,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A mirror wall facing the camera, with a bright red cube *behind* the camera. Screen space
/// cannot show the cube — it was never drawn — and there is nothing red in the sky, so red in
/// the wall came from a ray that left the frame.
fn cube_behind_the_camera(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 6.0).looking_at(Vec3::new(0.0, 2.0, -6.0), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    let plane = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(3.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.05, 0.05, 1.0],
        emissive: [8.0, 0.0, 0.0],
        ..Default::default()
    });
    // The plane's normal is +Y; a quarter turn about X stands it up facing the camera.
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 2.0, -6.0),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: plane,
            material: mirror,
        },
    ));
    // Behind the camera, which stands at z = 6 looking down -Z.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 11.0),
        MeshRenderer {
            mesh: cube,
            material: red,
        },
    ));
    world
}

/// Renders `frames` frames: the denoiser accumulates, so one frame is a noisy answer.
fn render(renderer: &mut Renderer, world: &World, frames: u32) -> ImageData {
    for _ in 0..frames {
        renderer.render_world(world).unwrap();
    }
    renderer.read_pixels().unwrap()
}

/// The middle of the frame, where the mirror shows what is straight behind the camera.
fn floor_pixel(image: &ImageData) -> [u8; 4] {
    image.pixel(WIDTH / 2, HEIGHT / 2)
}

/// The phase's point: a ray leaves the frame and comes back with what is behind the camera,
/// which no screen-space trace can do.
#[test]
fn a_mirror_shows_what_stands_behind_the_camera() {
    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let world = cube_behind_the_camera(&mut renderer);

    renderer.set_post_settings(traced(false));
    let plain = render(&mut renderer, &world, 2);
    renderer.set_post_settings(traced(true));
    let mirrored = render(&mut renderer, &world, 8);
    save(&plain, "ray_reflections_off.png");
    save(&mirrored, "ray_reflections_on.png");

    let before = floor_pixel(&plain);
    let after = floor_pixel(&mirrored);
    eprintln!("floor without reflections {before:?}, with {after:?}");
    assert!(
        i32::from(after[0]) > i32::from(before[0]) + 20,
        "the floor should redden where the cube behind the camera reflects: {before:?} -> \
         {after:?}"
    );
    assert!(
        after[0] > after[2] + 20,
        "and redden rather than brighten: {after:?}"
    );
}

/// The frame's stats say what was built: an instance per mesh in range, a BLAS the first time
/// each mesh is traced and none after.
#[test]
fn the_acceleration_structures_are_built_once_per_mesh() {
    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let world = cube_behind_the_camera(&mut renderer);

    renderer.set_post_settings(traced(false));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        (renderer.stats().ray_instances, renderer.stats().blas_builds),
        (0, 0),
        "a frame that traces nothing builds nothing"
    );

    renderer.set_post_settings(traced(true));
    renderer.render_world(&world).unwrap();
    let first = renderer.stats();
    assert_eq!(first.ray_instances, 2, "the floor and the cube");
    assert_eq!(first.blas_builds, 2, "one per mesh, the first time");
    renderer.render_world(&world).unwrap();
    let second = renderer.stats();
    assert_eq!(second.ray_instances, 2, "the TLAS is rebuilt every frame");
    assert_eq!(second.blas_builds, 0, "the BLASes are not");
}

/// The fallback the whole capability rests on: with ray tracing off, a frame is the Phase 13
/// screen-space frame, byte for byte.
#[test]
fn turning_ray_tracing_off_gives_the_screen_space_frame() {
    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let world = cube_behind_the_camera(&mut renderer);
    let screen_space = PostSettings {
        bloom_intensity: 0.0,
        reflections: Some(Reflections {
            mode: ReflectionMode::ScreenSpace,
            ..Default::default()
        }),
        ..Default::default()
    };

    renderer.set_post_settings(screen_space);
    let asked_for_screen_space = render(&mut renderer, &world, 3);

    // `Auto` with the device's ray tracing turned off is the same thing: the fallback is the
    // screen-space trace, not a black frame or a different one.
    renderer.set_ray_tracing(false).unwrap();
    renderer.set_post_settings(PostSettings {
        reflections: Some(Reflections::default()),
        ..screen_space
    });
    let forced_off = render(&mut renderer, &world, 3);
    save(&asked_for_screen_space, "ray_off_screen_space.png");
    save(&forced_off, "ray_off_auto.png");
    let differing = forced_off
        .rgba8
        .chunks(4)
        .zip(asked_for_screen_space.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "`Auto` without ray queries is the screen-space frame, but {differing} pixels differ"
    );

    renderer.set_ray_tracing(true).unwrap();
    assert_eq!(renderer.stats().ray_instances, 0, "nothing traced");
}

/// Two runs of the same frames trace the same rays: the Halton sequence is indexed by the
/// frame counter, never by a clock.
#[test]
fn the_same_frames_trace_the_same_way_twice() {
    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let world = cube_behind_the_camera(&mut renderer);
    renderer.set_post_settings(traced(true));
    let first = render(&mut renderer, &world, 6);

    let Some(mut second_renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let second_world = cube_behind_the_camera(&mut second_renderer);
    second_renderer.set_post_settings(traced(true));
    let second = render(&mut second_renderer, &second_world, 6);
    save(&first, "ray_repeat_first.png");
    save(&second, "ray_repeat_second.png");
    let differing = first
        .rgba8
        .chunks(4)
        .zip(second.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "{differing} pixels differ between two runs");
}

/// The debug views: the reflections on their own, and how far their rays went. Both turn the
/// trace on for the frame they are shown in, so inspecting one does not mean editing the scene.
#[test]
fn the_debug_views_show_the_rays_and_what_they_found() {
    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let world = cube_behind_the_camera(&mut renderer);
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        // Deliberately off: the views ask for the trace themselves.
        reflections: None,
        tonemapping: false,
        ..Default::default()
    });

    renderer.set_debug_view(ackee_render::DebugView::Reflections);
    let radiance = render(&mut renderer, &world, 4);
    save(&radiance, "ray_debug_reflections.png");
    let middle = floor_pixel(&radiance);
    assert!(
        middle[0] > middle[2] + 40,
        "the mirror's reflection is the red cube: {middle:?}"
    );

    renderer.set_debug_view(ackee_render::DebugView::ReflectionRays);
    let distance = render(&mut renderer, &world, 4);
    save(&distance, "ray_debug_ray_distance.png");
    let travelled = floor_pixel(&distance);
    assert!(
        travelled[0] == travelled[1] && travelled[1] == travelled[2],
        "ray distance is grey: {travelled:?}"
    );
    assert!(
        travelled[0] > 200,
        "the cube is ~17 m away in a 250 m range, so nearly white: {travelled:?}"
    );

    // Away from the cube the same mirror reflects the empty room behind the camera, which is
    // grey ambient rather than red: the view is showing the rays and not a tint.
    let elsewhere = radiance.pixel(WIDTH / 12, HEIGHT / 2);
    assert!(
        elsewhere[0] < middle[0] / 2,
        "off to the side the mirror shows no cube: {elsewhere:?} against {middle:?}"
    );
}

/// A skinned character joins the ray scene through a posed copy of its own in the arena: it
/// reflects where it is standing, not where its bind pose was, and moving it moves its
/// reflection.
#[test]
fn a_skinned_character_reflects_in_the_pose_it_is_in() {
    use ackee_asset::load_gltf;
    use ackee_render::SkinnedMeshRenderer;

    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_assets/models/robot.gltf");
    let model = load_gltf(path).unwrap();
    let skeleton = model.skeleton.clone().unwrap();
    let clip = model.animations.iter().find(|c| c.name == "Wave").unwrap();

    let mesh = renderer.upload_mesh(&model.primitives[0].mesh);
    let bright = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.6, 0.2, 1.0],
        emissive: [4.0, 2.0, 0.0],
        ..Default::default()
    });
    let plane = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 4.0).looking_at(Vec3::new(0.0, 1.0, -4.0), Vec3::Y),
        Camera {
            far: 100.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 1.0, -4.0),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: plane,
            material: mirror,
        },
    ));
    // Behind the camera, so only a traced ray can find it.
    let robot = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 8.0),
        SkinnedMeshRenderer {
            mesh,
            material: bright,
            joints: skeleton.palette(&skeleton.rest_pose()),
        },
    ));
    renderer.set_post_settings(traced(true));
    let standing = render(&mut renderer, &world, 8);
    save(&standing, "ray_skinned_standing.png");
    assert_eq!(
        renderer.stats().ray_skinned,
        1,
        "the character was posed into the arena"
    );
    let middle = floor_pixel(&standing);
    assert!(
        middle[0] > 40 && middle[0] > middle[2] + 20,
        "the mirror shows the character behind the camera: {middle:?}"
    );

    // The same character, mid-wave: the pose reaches the arena, so the reflection changes.
    let mut pose = skeleton.rest_pose();
    clip.sample(0.4, &mut pose);
    let posed = skeleton.palette(&pose);
    world
        .get_mut::<SkinnedMeshRenderer>(robot)
        .unwrap()
        .joints
        .clone_from(&posed);
    let waving = render(&mut renderer, &world, 8);
    save(&waving, "ray_skinned_waving.png");
    let differing = standing
        .rgba8
        .chunks(4)
        .zip(waving.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing > 50,
        "the reflection follows the pose, but only {differing} pixels changed"
    );

    // And when the character despawns, its arena copy goes with it.
    world.despawn(robot);
    render(&mut renderer, &world, 2);
    assert_eq!(renderer.stats().ray_skinned, 0);
}

/// Terrain joins the ray scene as a grid per resident tile, so a mirror shows the ground
/// behind the camera, and editing a tile's heights rebuilds its structure rather than leaving
/// a reflection of the old shape.
#[test]
fn terrain_tiles_join_the_ray_scene_and_follow_their_edits() {
    use ackee_render::{TerrainDesc, TerrainLayerLook, TerrainRenderer};
    use ackee_terrain::{TerrainAsset, TerrainLayer};

    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    // One 64 m tile of flat ground at 20 m, under a mirror wall the camera looks at.
    let mut asset =
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 13107);
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 64.0,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.6, 0.6, 0.6],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 4,
    });
    assert!(renderer.upload_terrain_tile(terrain, 0, 0, asset.tile(0, 0)));

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 26.0, 10.0).looking_at(Vec3::new(0.0, 26.0, -10.0), Vec3::Y),
        Camera {
            far: 200.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-32.0, 0.0, -32.0),
        TerrainRenderer { terrain },
    ));
    let plane = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 26.0, -10.0),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: plane,
            material: mirror,
        },
    ));

    renderer.set_post_settings(traced(true));
    let flat = render(&mut renderer, &world, 6);
    save(&flat, "ray_terrain_flat.png");
    assert_eq!(renderer.stats().ray_terrain_tiles, 1, "the resident tile");
    assert_eq!(
        renderer.stats().blas_builds,
        0,
        "nothing new to build once the mirror and the tile are done"
    );

    // Raise a patch of the ground. The tile's version moves, so its grid is written again and
    // its structure rebuilt.
    let rect = ackee_terrain::TileRect::from_corners(32, 32, 224, 224).unwrap();
    let tile = asset.tile_mut(0, 0);
    for row in rect.row..rect.row + rect.height {
        for column in rect.column..rect.column + rect.width {
            tile.set_height(column, row, 39321);
        }
    }
    assert!(renderer.update_terrain_tile_region(terrain, 0, 0, asset.tile(0, 0), rect));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().blas_builds,
        1,
        "the edited tile was rebuilt, and nothing else"
    );
    let raised = render(&mut renderer, &world, 6);
    save(&raised, "ray_terrain_raised.png");
    let differing = flat
        .rgba8
        .chunks(4)
        .zip(raised.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing > 100,
        "the reflected ground followed the edit, but only {differing} pixels changed"
    );
}

/// Every terrain tile's grid shares one index run in the arena. A tile streaming out gives
/// back its own vertices and nothing else: were it to free the shared run as well (once per
/// tile), the next mesh uploaded would be placed over the indices the tiles still standing
/// build and shade from.
#[test]
fn a_tile_streaming_out_leaves_the_shared_terrain_indices_alone() {
    use ackee_render::{TerrainDesc, TerrainLayerLook, TerrainRenderer};
    use ackee_terrain::{TerrainAsset, TerrainLayer};

    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    // Three 64 m tiles in a row, all within the ray distance of a camera over the middle one.
    let asset = TerrainAsset::from_heights((3, 1), vec![TerrainLayer::new("ground")], |_, _| 13107);
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 192.0,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.6, 0.6, 0.6],
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 4,
    });
    for x in 0..3 {
        assert!(renderer.upload_terrain_tile(terrain, x, 0, asset.tile(x, 0)));
    }
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 30.0, 0.0).looking_at(Vec3::new(0.0, 20.0, -20.0), Vec3::Y),
        Camera {
            far: 400.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-96.0, 0.0, -32.0),
        TerrainRenderer { terrain },
    ));
    renderer.set_post_settings(traced(true));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().ray_terrain_tiles,
        3,
        "every tile is in reach"
    );
    let written = renderer
        .read_ray_terrain_indices()
        .expect("a traced frame with terrain writes the shared run");
    assert_eq!(written.len(), 64 * 64 * 6);
    // The grid's first quad, as the ray scene lays it out.
    assert_eq!(&written[..6], &[0, 65, 66, 0, 66, 1]);

    // Two tiles stream out; the frame gives their grids back.
    assert!(renderer.remove_terrain_tile(terrain, 0, 0));
    assert!(renderer.remove_terrain_tile(terrain, 2, 0));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().ray_terrain_tiles,
        1,
        "the middle tile stays"
    );

    // A mesh uploaded now is placed at the next frame. Its indices must go somewhere free.
    let _sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 64, 48));
    renderer.render_world(&world).unwrap();
    let after = renderer
        .read_ray_terrain_indices()
        .expect("the middle tile keeps the run");
    let overwritten = written.iter().zip(&after).filter(|(a, b)| a != b).count();
    assert_eq!(
        overwritten,
        0,
        "the tile still standing builds from the same indices, but {overwritten} of {} were \
         written over",
        written.len()
    );
}

/// Under a sky of one colour there is nothing for a ray to find that the prefiltered
/// environment does not already say, so the traced frame has to settle on the frame without it.
/// That is the fallback chain's own consistency check: if the trace and the environment
/// disagreed here, every reflection in the engine would be a step brighter or darker than the
/// surface it sits on.
#[test]
fn a_rough_floor_under_a_uniform_sky_converges_on_the_prefiltered_environment() {
    use ackee_asset::environment::{Environment, EnvironmentSettings, HdrImage};

    let Some(mut renderer) = traced_renderer(WIDTH, HEIGHT) else {
        return;
    };
    // A sky of one radiance in every direction, so the prefiltered cube is that value at every
    // mip and a ray that leaves the floor finds the same value whichever way it went.
    let (width, height) = (64u32, 32u32);
    let sky = Environment::from_equirectangular(
        &HdrImage {
            width,
            height,
            rgb: vec![[0.6, 0.65, 0.8]; (width * height) as usize],
        },
        EnvironmentSettings {
            skybox_size: 32,
            specular_size: 32,
            specular_mips: 5,
            samples: 64,
        },
    );
    renderer.set_environment(Some(&sky));

    // A floor rough enough to need the denoiser's blur and smooth enough to be traced, with no
    // light but the sky: the direct term would hide the difference this is looking for.
    let plane = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let floor = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        metallic: 0.0,
        roughness: 0.25,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 4.0).looking_at(Vec3::new(0.0, 0.0, -2.0), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: plane,
            material: floor,
        },
    ));

    let screen_space = PostSettings {
        bloom_intensity: 0.0,
        reflections: None,
        ..Default::default()
    };
    renderer.set_post_settings(screen_space);
    let plain = render(&mut renderer, &world, 2);
    renderer.set_post_settings(traced(true));
    let converged = render(&mut renderer, &world, 32);
    save(&plain, "ray_uniform_sky_plain.png");
    save(&converged, "ray_uniform_sky_traced.png");

    // The mean error over the frame, in 8-bit levels. The floor fills most of it; the sky above
    // it is the same in both, so it only makes the average kinder, and the bound is tight
    // enough that it could not hide a floor that was wrong.
    let total: u32 = plain
        .rgba8
        .chunks(4)
        .zip(converged.rgba8.chunks(4))
        .map(|(a, b)| {
            a[..3]
                .iter()
                .zip(&b[..3])
                .map(|(x, y)| u32::from(x.abs_diff(*y)))
                .sum::<u32>()
        })
        .sum();
    let mean = total as f32 / (plain.rgba8.len() / 4 * 3) as f32;
    eprintln!("mean error after 32 frames: {mean:.3} levels");
    assert!(
        mean < 2.0,
        "the traced floor settles on the prefiltered environment, but is {mean:.3} levels off"
    );
}
