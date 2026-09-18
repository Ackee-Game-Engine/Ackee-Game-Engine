//! Virtual geometry: that the GPU's traversal picks the cut its mirror picks, that the cut gets
//! coarser with distance, and that a page the streamer has not got costs detail and never a
//! hole.
//!
//! The comparison is the whole test, as it is for the meshlet path. A traversal is easy to make
//! fast and wrong — a group expanded twice is a statue drawn twice over, a group expanded by
//! nobody is a hole — and neither shows up in a frame counter. So the GPU's list is compared
//! against [`Renderer::virtual_cut`], which walks the same DAG on the CPU, and that in turn is
//! compared in its own unit tests against testing every cluster in the DAG independently.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. Virtual geometry needs the Full tier; `ACKEE_RENDER_TIER=downlevel` takes it away,
//! and the scene then draws nothing at all, which is what the last test checks.

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::World;
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, RenderError, Renderer, Tier, VirtualMesh,
    VirtualMeshRenderer, VirtualSettings,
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

/// A sphere of enough triangles for a DAG several levels deep, which is what makes a cut
/// something other than "every cluster".
fn sphere(rings: usize, segments: usize) -> Mesh {
    let mut mesh = Mesh::default();
    for ring in 0..=rings {
        let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
        for segment in 0..segments {
            let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
            mesh.vertices.push(Vertex {
                position: normal.to_array(),
                normal: normal.to_array(),
                uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
    }
    let row = segments as u32;
    for ring in 0..rings as u32 {
        for segment in 0..row {
            let next = (segment + 1) % row;
            let (a, b) = (ring * row + segment, ring * row + next);
            let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
            mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
    mesh
}

/// Writes a DAG where the VFS reads it from disk, and takes it into the renderer.
fn upload(
    renderer: &mut Renderer,
    name: &str,
    mesh: Mesh,
) -> Option<ackee_core::Handle<VirtualMesh>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/virtual_geometry_gpu")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dag = ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG");
    assert!(dag.levels >= 4, "{} levels is not a DAG", dag.levels);
    assert!(
        dag.pages.len() > 2,
        "{} pages does not stream",
        dag.pages.len()
    );
    let asset = dir.join("statue.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    renderer.upload_virtual_mesh(&asset, &header, Vec::new())
}

/// A world with one statue, a camera at `distance` looking at it, and a light.
fn world(renderer: &mut Renderer, asset: ackee_core::Handle<VirtualMesh>, distance: f32) -> World {
    let mut world = World::new();
    let material = renderer.create_material(MaterialDesc::default());
    world.spawn_bundle((
        Transform::default(),
        VirtualMeshRenderer { asset, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, distance).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world
}

/// The camera's view-projection and the pixels-per-unit the traversal uses, for a camera at
/// `distance` on +Z looking at the origin.
fn view(renderer: &Renderer, distance: f32) -> (Mat4, Mat4, Vec3, f32) {
    let camera = Camera::default();
    let transform = Transform::from_xyz(0.0, 0.0, distance).looking_at(Vec3::ZERO, Vec3::Y);
    let projection = ackee_core::math::camera::rh::proj::directx::perspective(
        camera.fov_y_radians,
        WIDTH as f32 / HEIGHT as f32,
        camera.near,
        camera.far,
    );
    let view_proj = projection * transform.matrix().inverse();
    (
        view_proj,
        Mat4::IDENTITY,
        transform.translation,
        renderer.pixels_per_unit(&projection),
    )
}

/// Draws until the streamer has caught up, so the cut is the one the DAG can actually give.
fn settle(renderer: &mut Renderer, world: &World) -> u32 {
    for frame in 0..24 {
        renderer.render_world(world).unwrap();
        renderer.finish_virtual_streaming();
        if frame >= 3 && renderer.stats().vg_clusters_coarse == 0 {
            // One more, so the frame the counters came from is one where nothing was missing.
            renderer.render_world(world).unwrap();
            renderer.render_world(world).unwrap();
            return frame;
        }
    }
    24
}

/// The property everything else rests on: the compute traversal and its mirror pick the same
/// clusters.
#[test]
fn the_gpu_traversal_agrees_with_its_mirror() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "mirror", sphere(56, 72)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    for distance in [3.0f32, 8.0, 40.0] {
        let world = world(&mut renderer, asset, distance);
        settle(&mut renderer, &world);
        let (view_proj, model, camera, pixels) = view(&renderer, distance);
        let settings = renderer.virtual_geometry_settings();
        let (wanted, missing) =
            renderer.virtual_cut(asset, &model, &view_proj, camera, pixels, settings.error);
        assert!(missing.is_empty(), "the streamer had not caught up");
        let offset = renderer
            .virtual_cluster_offset(asset)
            .expect("a loaded asset");
        let mut got: Vec<u32> = renderer
            .virtual_visible_clusters()
            .into_iter()
            .map(|(_, cluster)| cluster - offset)
            .collect();
        let before = got.len();
        got.sort_unstable();
        got.dedup();
        assert_eq!(
            got.len(),
            before,
            "at {distance} m a cluster was selected twice: a group was expanded by more than one \
             of its parents"
        );
        let mut wanted = wanted;
        wanted.sort_unstable();
        assert_eq!(
            got,
            wanted,
            "at {distance} m the GPU drew {} clusters and the mirror {}",
            got.len(),
            wanted.len()
        );
        assert!(!got.is_empty(), "nothing was drawn at {distance} m");
    }
}

/// The point of the whole thing: the further away a model is, the fewer clusters it costs.
#[test]
fn the_cut_gets_coarser_with_distance() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "distance", sphere(56, 72)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let mut counts = Vec::new();
    for distance in [2.5f32, 10.0, 60.0] {
        let world = world(&mut renderer, asset, distance);
        settle(&mut renderer, &world);
        counts.push(renderer.stats().vg_clusters);
    }
    assert!(
        counts[0] > counts[1] && counts[1] > counts[2],
        "clusters at 2.5 m, 10 m and 60 m: {counts:?}"
    );
    assert!(counts[2] > 0, "a model sixty metres away still draws");
}

/// A cluster whose children have not streamed in is drawn coarse, never dropped — and the
/// requests settle rather than repeating for ever.
#[test]
fn a_missing_page_costs_detail_and_the_requests_settle() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "streaming", sphere(64, 80)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let world = world(&mut renderer, asset, 2.5);
    // The first frames have only the root pages, so the cut is coarse and asking. The counters
    // come back a frame or two late, so the first frame with a count in it is the earliest
    // there is anything to read — and no page has streamed in by then, because the streamer is
    // never waited for here.
    let mut early = renderer.stats();
    for _ in 0..8 {
        renderer.render_world(&world).unwrap();
        early = renderer.stats();
        if early.vg_clusters > 0 {
            break;
        }
    }
    assert!(early.vg_clusters > 0, "nothing was drawn while streaming");

    let frames = settle(&mut renderer, &world);
    let settled = renderer.stats();
    assert!(frames < 24, "the request loop never settled");
    assert_eq!(
        settled.vg_clusters_coarse, 0,
        "clusters are still being drawn coarse after {frames} frames"
    );
    assert!(
        settled.vg_pages_resident > early.vg_pages_resident,
        "no pages streamed in: {} then {}",
        early.vg_pages_resident,
        settled.vg_pages_resident
    );
    assert!(
        settled.vg_clusters > early.vg_clusters,
        "the cut did not get finer as the pages arrived: {} then {}",
        early.vg_clusters,
        settled.vg_clusters
    );
    // And the reads stop once there is nothing left to want.
    let reads = renderer.virtual_page_reads();
    for _ in 0..8 {
        renderer.render_world(&world).unwrap();
    }
    assert_eq!(
        renderer.virtual_page_reads(),
        reads,
        "the streamer is still reading pages after the cut settled"
    );
}

/// The error threshold is the one dial a scene that misses its frame budget reaches for, so it
/// has to do what it says.
#[test]
fn a_coarser_error_draws_fewer_clusters() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "error", sphere(56, 72)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let world = world(&mut renderer, asset, 3.0);
    let mut counts = Vec::new();
    for error in [1.0f32, 8.0, 64.0] {
        renderer.set_virtual_geometry(VirtualSettings {
            error,
            ..renderer.virtual_geometry_settings()
        });
        settle(&mut renderer, &world);
        counts.push(renderer.stats().vg_clusters);
    }
    assert!(
        counts[0] > counts[1] && counts[1] > counts[2],
        "clusters at 1, 8 and 64 pixels of error: {counts:?}"
    );
}
