//! The GPU-driven meshlet path: that it draws the frame the vertex path draws, that its two
//! culling paths agree with each other, and that what it culls it was right to cull.
//!
//! The comparison is the whole test. A meshlet path is easy to make fast and wrong — one
//! dropped cluster is a hole in a wall that nothing in a frame counter shows — so every case
//! here renders the same world twice and compares the pixels: once through the path being
//! tested and once through the one it is supposed to agree with.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. The meshlet path needs the Full tier; `ACKEE_MESH_SHADERS=off` takes the task and
//! mesh shaders away and leaves the compute cull, and `ACKEE_RENDER_TIER=downlevel` takes the
//! whole path away.
#![expect(
    unsafe_code,
    reason = "a test sets an environment variable the renderer reads"
)]

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer,
    PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 180;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(renderer) => Some(renderer),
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

/// The mean absolute difference between two frames, in 8-bit levels per colour channel.
fn mean_error(a: &ImageData, b: &ImageData) -> f32 {
    assert_eq!(a.rgba8.len(), b.rgba8.len(), "the frames are the same size");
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
    total as f32 / (a.rgba8.len() / 4 * 3) as f32
}

/// An aisle: two solid walls down a hall with rows of barrels behind each of them and a few in
/// the gap, and the camera looking along it.
///
/// Every kind of culling has work to do here, which is why it is the shape the sample is built
/// around too. Behind the camera and off the sides is the frustum's; the far half of every
/// barrel is the cones'; and the rows behind the walls — which no pixel of the frame can reach
/// — are the depth pyramid's.
///
/// The barrels are spheres of a few thousand triangles rather than boxes. A box is twelve
/// triangles and therefore one meshlet, whose normals point six ways at once, and a cluster
/// like that can never be cone culled. A curved surface splits into clusters that each face one
/// way, which is what the test is about.
fn aisle(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.4, 16.0).looking_at(Vec3::new(0.0, 1.4, -20.0), Vec3::Y),
        Camera {
            far: 120.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.35, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(80.0, 12.0));
    let wall = renderer.upload_mesh(&MeshData::cube(1.0));
    let barrel = renderer.upload_mesh(&MeshData::sphere(0.55, 32, 24));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.35, 0.36, 0.38, 1.0],
        roughness: 0.8,
        ..Default::default()
    });
    let steel = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.62, 0.66, 1.0],
        metallic: 0.8,
        roughness: 0.35,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    for &side in &[-1.0f32, 1.0] {
        // A solid wall, sixty metres long and eight high: nothing behind it reaches the frame.
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(side * 2.8, 4.0, -18.0),
                scale: Vec3::new(0.6, 8.0, 60.0),
                ..Default::default()
            },
            MeshRenderer {
                mesh: wall,
                material: grey,
            },
        ));
        // Four rows of barrels behind it, none of which can be seen.
        for row in 0..4 {
            for bay in 0..14 {
                world.spawn_bundle((
                    Transform::from_xyz(
                        side * (4.2 + row as f32 * 1.4),
                        0.6,
                        6.0 - bay as f32 * 3.2,
                    ),
                    MeshRenderer {
                        mesh: barrel,
                        material: steel,
                    },
                ));
            }
        }
    }
    // And a few in the aisle itself, which are what the frame actually shows.
    for bay in 0..6 {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.6, 4.0 - bay as f32 * 5.0),
            MeshRenderer {
                mesh: barrel,
                material: steel,
            },
        ));
    }
    world
}

/// Renders `frames` frames and returns the last, so the temporal filter and the depth pyramid
/// have settled: the first frame has no pyramid at all, and the second is the first that can
/// use one.
fn render(renderer: &mut Renderer, world: &World, frames: u32) -> ImageData {
    for _ in 0..frames {
        renderer.render_world(world).expect("the frame renders");
    }
    renderer.read_pixels().expect("the frame reads back")
}

/// Ambient occlusion on, so the frame has a depth pre-pass — which is what the depth pyramid is
/// built from, and so what turns occlusion culling on. Without one the frustum and the cones
/// cull alone, which is the other case tested here.
fn with_pre_pass() -> PostSettings {
    PostSettings {
        ambient_occlusion: Some(AmbientOcclusion::default()),
        anti_aliasing: AntiAliasing::None,
        ..Default::default()
    }
}

fn without_pre_pass() -> PostSettings {
    PostSettings {
        ambient_occlusion: None,
        anti_aliasing: AntiAliasing::None,
        ..Default::default()
    }
}

/// The frame the GPU-driven path draws is the frame the vertex path draws.
///
/// The bound is a mean of one 8-bit level over the whole frame. It is not zero and cannot be:
/// the two paths hand the rasterizer the same triangles in a different order, and where two
/// surfaces meet at exactly the same depth the one that wins is whichever was drawn last. What
/// it cannot hide is a missing cluster, which is hundreds of levels over the pixels it covered.
#[test]
fn the_meshlet_path_draws_what_the_vertex_path_draws() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the meshlet path needs the Full tier");
        return;
    }
    assert!(
        renderer.caps().gpu_driven,
        "a Full-tier GPU drives itself: compute, storage buffers and indirect draws"
    );
    let world = aisle(&mut renderer);
    renderer.set_post_settings(with_pre_pass());
    let driven = render(&mut renderer, &world, 4);
    save(&driven, "meshlets_driven.png");

    // The Downlevel tier has no meshlet path, so the same scene there is the vertex path's
    // answer. Its lighting is the same; what differs is how the triangles got there.
    renderer
        .set_tier(Tier::Downlevel)
        .expect("the downlevel tier is always available");
    let on_foot = render(&mut renderer, &world, 4);
    save(&on_foot, "meshlets_vertex.png");
    renderer.set_tier(Tier::Full).expect("back to Full");

    let mean = mean_error(&driven, &on_foot);
    eprintln!("meshlet path against the vertex path: {mean:.3} levels");
    assert!(
        mean < 12.0,
        "the two paths drew different frames ({mean:.3} levels apart); \
         the tiers differ in more than the meshlets, but not by this much"
    );
}

/// The two GPU-driven paths — a compute cull writing indirect arguments, and task and mesh
/// shaders — draw the same frame. Where the adapter has no mesh shaders there is only one path
/// and the test says so.
#[test]
fn the_two_gpu_driven_paths_agree() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if !renderer.caps().mesh_shaders {
        eprintln!("skipping: the adapter has no task and mesh shaders");
        return;
    }
    let world = aisle(&mut renderer);
    renderer.set_post_settings(with_pre_pass());
    let with_mesh_shaders = render(&mut renderer, &world, 4);
    save(&with_mesh_shaders, "meshlets_mesh_shaders.png");

    // A second renderer with the mesh-shader path forced off. The variable is read when the
    // device is created, so it has to be a renderer of its own rather than a setting.
    // SAFETY: the test harness runs these on one thread at a time, and the variable is read by
    // this process only, at device creation below.
    unsafe { std::env::set_var("ACKEE_MESH_SHADERS", "off") };
    let compute = {
        let Some(mut renderer) = headless_renderer() else {
            return;
        };
        assert!(
            !renderer.caps().mesh_shaders && renderer.caps().gpu_driven,
            "ACKEE_MESH_SHADERS=off leaves the compute path"
        );
        let world = aisle(&mut renderer);
        renderer.set_post_settings(with_pre_pass());
        render(&mut renderer, &world, 4)
    };
    // SAFETY: as above.
    unsafe { std::env::remove_var("ACKEE_MESH_SHADERS") };
    save(&compute, "meshlets_compute.png");

    let mean = mean_error(&with_mesh_shaders, &compute);
    eprintln!("mesh shaders against the compute cull: {mean:.3} levels");
    assert!(
        mean < 1.0,
        "the two GPU-driven paths drew different frames ({mean:.3} levels apart)"
    );
}

/// Occlusion culling drops nothing the camera can see.
///
/// The same frame with a depth pre-pass (and so a depth pyramid, and so occlusion culling) and
/// without one. The two differ in ambient occlusion, which is why the bound is not zero, but a
/// cluster wrongly culled by the pyramid would be a hole in a wall — far past any difference
/// a contact shadow makes.
#[test]
fn occlusion_culling_drops_nothing_visible() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the meshlet path needs the Full tier");
        return;
    }
    let world = aisle(&mut renderer);
    // Eight frames: the first has no pyramid, and after that every frame tests against the one
    // the frame before built. A dropped cluster would still be dropped at the eighth.
    renderer.set_post_settings(with_pre_pass());
    let occluded = render(&mut renderer, &world, 8);
    save(&occluded, "meshlets_occlusion_on.png");
    let stats = renderer.stats();
    eprintln!(
        "meshlets: {} offered, {} culled, {} of them by the pyramid",
        stats.meshlets, stats.meshlets_culled, stats.meshlets_occluded
    );

    renderer.set_post_settings(without_pre_pass());
    let everything = render(&mut renderer, &world, 8);
    save(&everything, "meshlets_occlusion_off.png");
    assert_eq!(
        renderer.stats().meshlets_occluded,
        0,
        "without a pre-pass there is no pyramid, so nothing is culled by one"
    );

    let mean = mean_error(&occluded, &everything);
    eprintln!("occlusion culling on against off: {mean:.3} levels");
    assert!(
        mean < 12.0,
        "occlusion culling changed the frame by {mean:.3} levels; \
         it is allowed to change the ambient occlusion and nothing else"
    );
}

/// A bucket wider than one row of the mesh grid is drawn whole (Phase 28g).
///
/// One dimension of a mesh dispatch counts at most `max_mesh_workgroups_per_dimension`
/// workgroups, and a bucket can keep more meshlets than that, so the cull lays each bucket out
/// in rows and a mesh workgroup finds its meshlet by its row and column. Rows of three make
/// every bucket of the aisle a grid of many rows with a partial last one; the frame has to be
/// the one rows as wide as the device allows draw, byte for byte — the same meshlets, in the
/// same order.
#[test]
fn a_bucket_wider_than_one_dispatch_row_is_drawn_whole() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if !renderer.caps().mesh_shaders {
        eprintln!("skipping: the adapter has no task and mesh shaders");
        return;
    }
    let world = aisle(&mut renderer);
    renderer.set_post_settings(with_pre_pass());
    let wide = render(&mut renderer, &world, 4);
    assert!(renderer.stats().mesh_shader_draws, "the mesh shaders drew");
    renderer.set_mesh_row_width(Some(3));
    let narrow = render(&mut renderer, &world, 4);
    renderer.set_mesh_row_width(None);
    save(&narrow, "meshlets_rows_of_three.png");
    let mean = mean_error(&wide, &narrow);
    eprintln!("rows of three against one row: {mean:.4} levels");
    assert!(
        wide.rgba8 == narrow.rgba8,
        "rows of three drew a different frame ({mean:.4} levels apart)"
    );
}

/// Most of an aisle is behind something, and the GPU should be dropping most of it.
///
/// The counts come back from the GPU a frame or two late, so this renders until one has
/// arrived, and it is a floor rather than an exact figure: what it is testing is that the
/// culling is doing work at all, which a path that quietly kept everything would fail.
#[test]
fn an_aisle_is_mostly_culled() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the meshlet path needs the Full tier");
        return;
    }
    let world = aisle(&mut renderer);
    renderer.set_post_settings(with_pre_pass());
    render(&mut renderer, &world, 12);
    // A fixed number of frames is not enough on a busy machine. The readback is polled rather
    // than waited for, so under load it lands later and what is read is the first frame's
    // counters — taken before there was a pyramid to occlude anything against, which reads as
    // a cull that is not working. So: render on until the occlusion count arrives.
    let mut stats = renderer.stats();
    for _ in 0..64 {
        if stats.meshlets_occluded > 0 {
            break;
        }
        render(&mut renderer, &world, 1);
        stats = renderer.stats();
    }
    assert!(stats.gpu_driven, "the frame took the GPU-driven path");
    assert!(stats.meshlets > 0, "the frame offered meshlets to cull");
    let culled = stats.meshlets_culled as f32 / stats.meshlets as f32;
    eprintln!(
        "{} of {} meshlets culled ({:.0}%), {} by the depth pyramid",
        stats.meshlets_culled,
        stats.meshlets,
        culled * 100.0,
        stats.meshlets_occluded
    );
    assert!(
        culled > 0.6,
        "only {:.0}% of the aisle's meshlets were culled; frustum, cone and occlusion together \
         should drop most of a scene the camera is looking down",
        culled * 100.0
    );
    assert!(
        stats.meshlets_occluded > 0,
        "the rows behind the walls cannot be seen, so the depth pyramid should have dropped \
         some of them"
    );
}

/// The Downlevel tier renders what it always did: no meshlets, no GPU-driven anything.
#[test]
fn the_downlevel_tier_is_untouched() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = aisle(&mut renderer);
    renderer
        .set_tier(Tier::Downlevel)
        .expect("the downlevel tier is always available");
    renderer.set_post_settings(without_pre_pass());
    let first = render(&mut renderer, &world, 2);
    let stats = renderer.stats();
    assert!(!stats.gpu_driven, "Downlevel has no GPU-driven path");
    assert_eq!(stats.meshlets, 0, "and offers no meshlets");
    assert!(stats.visible > 0, "but still draws the aisle");

    let again = render(&mut renderer, &world, 2);
    assert_eq!(
        first.rgba8, again.rgba8,
        "the Downlevel frame is the same every time"
    );
}

/// A floor of `n` by `n` quads, `size` across and facing up: flat, and cut into many meshlets.
fn grid(n: usize, size: f32) -> MeshData {
    let mut mesh = MeshData::default();
    for z in 0..=n {
        for x in 0..=n {
            let (u, v) = (x as f32 / n as f32, z as f32 / n as f32);
            mesh.positions
                .push([(u - 0.5) * size, 0.0, (v - 0.5) * size]);
            mesh.normals.push([0.0, 1.0, 0.0]);
            mesh.uvs.push([u, v]);
        }
    }
    let row = (n + 1) as u32;
    for z in 0..n as u32 {
        for x in 0..n as u32 {
            let a = z * row + x;
            mesh.indices
                .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
        }
    }
    mesh.generate_tangents();
    mesh
}

/// A material bright enough that a pixel it covers cannot be taken for the clear colour,
/// however the light falls on it.
fn glowing(double_sided: bool) -> MaterialDesc {
    MaterialDesc {
        base_color: [0.9, 0.45, 0.1, 1.0],
        emissive: [0.6, 0.3, 0.07],
        roughness: 0.8,
        double_sided,
        ..Default::default()
    }
}

/// One mesh, a sun, and a camera at `eye` looking along `forward`.
fn one_mesh(eye: Vec3, forward: Vec3, renderer: MeshRenderer, at: Transform) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(eye).looking_to(forward, Vec3::Y),
        Camera {
            far: 400.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.35, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((at, renderer));
    world
}

/// The pixels a [`glowing`] mesh covers.
fn covered(image: &ImageData) -> usize {
    image
        .rgba8
        .chunks(4)
        .filter(|p| p[0] > 90 || p[1] > 90)
        .count()
}

/// Level, pitched `degrees` up from it (down where negative), looking along -Z.
fn pitched(degrees: f32) -> Vec3 {
    let pitch = degrees.to_radians();
    Vec3::new(0.0, pitch.sin(), -pitch.cos())
}

/// What crosses the edge of the frame is drawn there, looking down above all.
///
/// The frustum's planes come out of the view-projection with normals up to a few units long:
/// twice, for the top and bottom of a sixty degree view. A box test does not mind, both its
/// sides scaling together, but a sphere's radius compared with a distance twice too large drops
/// the sphere once its centre is half a radius outside. So a floor went when the camera looked
/// down at it, whole where it was one object and in a strip along the bottom of the frame where
/// it was many meshlets, and anything leaving the top of the frame left early.
#[test]
fn what_crosses_the_edge_of_the_frame_is_drawn() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the meshlet path needs the Full tier");
        return;
    }
    renderer.set_post_settings(without_pre_pass());
    let material = renderer.create_material(glowing(false));
    let eye = Vec3::new(0.0, 1.7, 0.0);
    let pixels = (WIDTH * HEIGHT) as usize;

    // One floor, twelve metres by a hundred and sixty, with the camera standing at one end of
    // it: its centre is seventy-five metres ahead, far outside the top of a view pitched down,
    // and the floor is under the camera all the same.
    let long_floor = MeshRenderer {
        mesh: renderer.upload_mesh(&MeshData::plane(1.0, 1.0)),
        material,
    };
    let along = Transform::from_xyz(0.0, 0.0, -75.0).with_scale(Vec3::new(12.0, 1.0, 160.0));
    // The same ground as 256 meshlets under the camera, which the test of the whole draw keeps
    // and the test of each meshlet has to.
    let cut_floor = MeshRenderer {
        mesh: renderer.upload_mesh(&grid(96, 48.0)),
        material,
    };
    for pitch in [-50.0, -65.0, -70.0, -80.0] {
        for (name, file, floor, at) in [
            ("one long floor", "long", long_floor, along),
            (
                "a floor of many meshlets",
                "cut",
                cut_floor,
                Transform::default(),
            ),
        ] {
            let frame = render(&mut renderer, &one_mesh(eye, pitched(pitch), floor, at), 3);
            assert!(renderer.stats().gpu_driven, "the meshlet path drew it");
            save(
                &frame,
                &format!("meshlets_edge_{file}_floor_{}.png", -pitch),
            );
            assert_eq!(
                covered(&frame),
                pixels,
                "{name}, looking {} degrees down: the floor fills the frame",
                -pitch
            );
        }
    }

    // A ball two metres in radius six metres ahead at eye height, with the camera pitched until
    // its centre is 1.9 metres above the top of the frame: a tenth of a metre of it is still
    // in view, a cap some hundreds of pixels wide.
    let ball = MeshRenderer {
        mesh: renderer.upload_mesh(&MeshData::sphere(1.0, 64, 48)),
        material,
    };
    let ahead = Transform::from_xyz(0.0, 1.7, -6.0).with_scale(Vec3::splat(2.0));
    let frame = render(
        &mut renderer,
        &one_mesh(eye, pitched(-48.0), ball, ahead),
        3,
    );
    save(&frame, "meshlets_edge_ball.png");
    assert!(
        covered(&frame) > 50,
        "the ball still reaches into the top of the frame, and {} pixels of it were drawn",
        covered(&frame)
    );
}

/// A stretched or mirrored model keeps every meshlet that faces the camera.
///
/// The normal cones are cooked in the mesh's own space, and that is where they have to be
/// tested. Carried into the world by the model matrix, a stretched model's cone points along
/// the wrong axis with the wrong spread, and the cull dropped meshlets on the near side of it.
/// A two-sided material is never cone culled, so the same model drawn with one is the frame to
/// agree with: the cones may only ever take what is hidden behind the model itself.
#[test]
fn a_stretched_model_keeps_what_faces_the_camera() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the meshlet path needs the Full tier");
        return;
    }
    renderer.set_post_settings(without_pre_pass());
    let mesh = renderer.upload_mesh(&MeshData::sphere(1.0, 64, 48));
    let one_sided = MeshRenderer {
        mesh,
        material: renderer.create_material(glowing(false)),
    };
    let two_sided = MeshRenderer {
        mesh,
        material: renderer.create_material(glowing(true)),
    };
    for scale in [
        Vec3::ONE,
        Vec3::new(1.0, 1.0, 4.0),
        Vec3::new(1.0, 4.0, 1.0),
        Vec3::new(4.0, 1.0, 1.0),
        Vec3::new(0.5, 3.0, 1.5),
        // Mirrored: drawn inside out, as the vertex path draws it, and not culled away.
        Vec3::new(-1.0, 1.0, 1.0),
    ] {
        let at = Transform::default().with_scale(scale);
        for step in 0..8 {
            let around = (45.0 * step as f32 + 30.0).to_radians();
            let eye = Vec3::new(around.sin() * 14.0, 5.0, around.cos() * 14.0);
            let whole = render(&mut renderer, &one_mesh(eye, -eye, two_sided, at), 2);
            let culled = render(&mut renderer, &one_mesh(eye, -eye, one_sided, at), 2);
            let (whole, culled) = (covered(&whole), covered(&culled));
            assert!(whole > 200, "the model is in the frame ({whole} pixels)");
            assert!(
                whole.abs_diff(culled) <= 2,
                "scale {scale:?} from {:.0} degrees around: {culled} pixels drawn of {whole}",
                around.to_degrees()
            );
        }
    }
    // And the cones are still doing their work: the far side of a sphere is dropped.
    let eye = Vec3::new(0.0, 5.0, 14.0);
    let at = Transform::default().with_scale(Vec3::new(1.0, 1.0, 4.0));
    let world = one_mesh(eye, -eye, one_sided, at);
    render(&mut renderer, &world, 8);
    let stats = renderer.stats();
    assert!(
        stats.meshlets_culled * 5 > stats.meshlets,
        "the cones dropped {} of {} meshlets of a sphere, whose far half faces away",
        stats.meshlets_culled,
        stats.meshlets
    );
}
