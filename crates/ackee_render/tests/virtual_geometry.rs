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
//! and the renderer then refuses the asset outright, which is what sends a virtual model to the
//! proxy `ackee_engine` cooked beside it (`a_downlevel_device_has_no_cluster_path`, and
//! `a_virtual_model_resolves_to_its_proxy` in `ackee_engine`'s own tests).

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::World;
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Appearance, Camera, DirectionalLight, MaterialDesc, RenderError, Renderer, Tier, VirtualMesh,
    VirtualMeshRenderer, VirtualRasterPath, VirtualSettings,
};
use ackee_scene::Transform;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 180;

/// Serializes this file's tests, as `screen_space.rs` serializes its own and for the same
/// reason: nine renderers on one device, each streaming pages and reading counters back, and
/// the readbacks start landing a frame late. A cut measured against another test's frame is
/// not a cut this file has anything to say about.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A renderer that streams on a schedule, as the engine's fixed-step runs do.
///
/// The traversal's counters and page requests come back through a readback the frame never
/// waits for, so on its own a frame's [`Renderer::stats`] hold whichever earlier frame's copy
/// has landed: three or four frames back when measured here, more on a busy GPU, and zeros
/// until the first one lands. [`settle`] reads "nothing drawn coarse" as "the cut is
/// finished", and a zero that only means "nothing has come back yet" — or a count left over
/// from the camera's previous distance — ended it early, on whatever cut the root pages give.
/// Deterministic streaming waits for each frame's readback before the next frame is laid
/// out, so the counters are always the previous frame's, and a count read here is one the
/// test can say which frame it came from.
fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            renderer.set_deterministic_streaming(true);
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// The rasters this device draws virtual geometry with: the vertex path everywhere, and the mesh
/// path where it has mesh shaders (Phase 28g). The tests that look at a frame run over each, so
/// both are held to the same tolerances; `ACKEE_MESH_SHADERS=off` runs them on the vertex path
/// alone.
fn rasters(renderer: &Renderer) -> Vec<VirtualRasterPath> {
    let mut rasters = vec![VirtualRasterPath::Vertex];
    if renderer.caps().mesh_shaders {
        rasters.push(VirtualRasterPath::Mesh);
    }
    rasters
}

/// Draws virtual geometry with `raster` from the next frame on, keeping every other setting.
fn set_raster(renderer: &mut Renderer, raster: VirtualRasterPath) {
    renderer.set_virtual_geometry(VirtualSettings {
        raster,
        ..renderer.virtual_geometry_settings()
    });
}

/// That the last frame drew with `raster`, so a test of the mesh path is not quietly a second
/// run of the vertex one.
fn assert_drew_with(renderer: &Renderer, raster: VirtualRasterPath) {
    let stats = renderer.stats();
    let wanted = raster.resolve(renderer.caps().mesh_shaders);
    assert_eq!(
        (stats.vg_raster_mesh, stats.vg_raster_amplified),
        (
            wanted != ackee_render::RasterPath::Vertex,
            wanted == ackee_render::RasterPath::MeshAmplified
        ),
        "the frame was drawn with {raster:?}"
    );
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
    renderer.upload_virtual_mesh(&asset, &header, Vec::new(), None)
}

/// A world with one statue, a camera at `distance` looking at it, and a light.
fn light() -> DirectionalLight {
    DirectionalLight {
        // Virtual geometry has no shadow pass of its own yet, so a shadowing light would be
        // comparing two different scenes rather than two ways of drawing one.
        shadows: false,
        ..Default::default()
    }
}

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
        light(),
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
///
/// The counters are the previous frame's ([`headless_renderer`] streams deterministically), so
/// from the fourth frame on they describe this world and these settings rather than whatever
/// was drawn before the call.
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
    let _gpu = one_at_a_time();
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
    let _gpu = one_at_a_time();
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
    let _gpu = one_at_a_time();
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
    // come back a frame late, so the first frame with a count in it is the earliest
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
    let _gpu = one_at_a_time();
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

/// The picture is the point. A virtual sphere and the same sphere drawn the ordinary way should
/// look the same — and a frame drawn without the asset should not look like either.
#[test]
fn a_virtual_model_renders() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "renders", sphere(48, 64)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let world = world(&mut renderer, asset, 3.0);
    settle(&mut renderer, &world);
    let drawn = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        drawn
            .save_png(std::path::PathBuf::from(dir).join("virtual_sphere.png"))
            .unwrap();
    }

    // An empty world, for the background the statue is supposed to stand out from.
    let mut empty = World::new();
    empty.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    empty.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        light(),
    ));
    renderer.render_world(&empty).unwrap();
    let background = renderer.read_pixels().unwrap();

    let lit = drawn
        .rgba8
        .chunks(4)
        .zip(background.rgba8.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    let pixels = drawn.rgba8.len() / 4;
    assert!(
        lit * 20 > pixels,
        "only {lit} of {pixels} pixels differ from an empty frame: the statue is not there"
    );
    // And it is lit rather than a flat silhouette: a sphere under a directional light has a
    // range of brightnesses across it.
    let mut levels: Vec<u8> = drawn
        .rgba8
        .chunks(4)
        .zip(background.rgba8.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .map(|(a, _)| a[0])
        .collect();
    levels.sort_unstable();
    let spread = levels[levels.len() - 1] - levels[0];
    assert!(spread > 20, "the statue is a flat {spread} levels across");
}

/// A model that crosses the edge of the frame is drawn there as the vertex path draws it: two
/// spheres a model apart, the left one's centre outside the left plane by four fifths of its
/// radius. The traversal compared the unnormalized planes with a bare radius, which culled the
/// clusters crossing the edge (the villa lost a statue that way, Phase 71).
#[test]
fn a_model_across_the_edge_of_the_frame_is_drawn() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    // The left plane, `row 3 + row 0` as `Frustum` builds it, and the x on the axis where its
    // true distance is -0.8: a unit sphere there pokes a fifth of its radius into the frame.
    let (view_proj, _, _, _) = view(&renderer, 3.0);
    let plane = view_proj.row(3) + view_proj.row(0);
    let x = (-0.8 * plane.truncate().length() - plane.w) / plane.x;
    let mut mesh = sphere(48, 64);
    let count = mesh.vertices.len() as u32;
    let right: Vec<Vertex> = mesh.vertices.clone();
    for vertex in &mut mesh.vertices {
        vertex.position[0] += x;
    }
    mesh.vertices.extend(right.into_iter().map(|mut v| {
        v.position[0] -= x;
        v
    }));
    let indices: Vec<u32> = mesh.indices.iter().map(|i| i + count).collect();
    mesh.indices.extend(indices);
    let Some(asset) = upload(&mut renderer, "edge", mesh.clone()) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    renderer.set_virtual_geometry(VirtualSettings {
        error: 1e-4,
        ..renderer.virtual_geometry_settings()
    });
    let world = world(&mut renderer, asset, 3.0);
    settle(&mut renderer, &world);
    let virtual_frame = renderer.read_pixels().unwrap();

    let data = ackee_asset::MeshData {
        positions: mesh.vertices.iter().map(|v| v.position).collect(),
        normals: mesh.vertices.iter().map(|v| v.normal).collect(),
        uvs: mesh.vertices.iter().map(|v| v.uv).collect(),
        tangents: mesh.vertices.iter().map(|v| v.tangent).collect(),
        indices: mesh.indices.clone(),
        ..Default::default()
    };
    let handle = renderer.upload_mesh(&data);
    let material = renderer.create_material(MaterialDesc::default());
    let mut vertex_world = World::new();
    vertex_world.spawn_bundle((
        Transform::default(),
        ackee_render::MeshRenderer {
            mesh: handle,
            material,
        },
    ));
    vertex_world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    vertex_world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        light(),
    ));
    renderer.render_world(&vertex_world).unwrap();
    let vertex_frame = renderer.read_pixels().unwrap();

    // The left quarter of the frame, where only the sliver of the left sphere is.
    let lit = |frame: &ackee_asset::ImageData, other: &ackee_asset::ImageData| {
        let width = frame.width as usize;
        frame
            .rgba8
            .chunks(4)
            .zip(other.rgba8.chunks(4))
            .enumerate()
            .filter(|(i, (a, b))| i % width < width / 4 && a[..3] != b[..3])
            .count()
    };
    let mut empty = World::new();
    empty.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    renderer.render_world(&empty).unwrap();
    let background = renderer.read_pixels().unwrap();
    let vertex = lit(&vertex_frame, &background);
    let drawn = lit(&virtual_frame, &background);
    assert!(
        vertex > 50,
        "the sliver is {vertex} pixels on the vertex path"
    );
    assert!(
        drawn * 10 >= vertex * 9,
        "{drawn} pixels of the sliver drawn as clusters against {vertex} on the vertex path: \
         the clusters crossing the edge of the frame were culled"
    );
}

/// The one that says the reconstruction is right: at a fine enough error the cut is the source
/// mesh, and the visibility buffer's shading has to match what the vertex path makes of exactly
/// those triangles.
///
/// Everything the resolve does that a fragment shader gets for free is under test here — the
/// barycentrics, the perspective correction, the winding, the texture gradients — because any
/// of them being wrong shows up as a difference and nothing else does.
#[test]
fn level_zero_shades_like_the_vertex_path() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let mesh = sphere(40, 56);
    let Some(asset) = upload(&mut renderer, "parity", mesh.clone()) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    // An error far below a pixel, so the traversal takes the cut all the way down.
    renderer.set_virtual_geometry(VirtualSettings {
        error: 1e-4,
        ..renderer.virtual_geometry_settings()
    });
    let world = world(&mut renderer, asset, 3.0);
    let mut virtual_frames = Vec::new();
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        settle(&mut renderer, &world);
        assert_drew_with(&renderer, raster);
        virtual_frames.push((raster, renderer.read_pixels().unwrap()));
    }
    // The same triangles through the ordinary path.
    let data = ackee_asset::MeshData {
        positions: mesh.vertices.iter().map(|v| v.position).collect(),
        normals: mesh.vertices.iter().map(|v| v.normal).collect(),
        uvs: mesh.vertices.iter().map(|v| v.uv).collect(),
        tangents: mesh.vertices.iter().map(|v| v.tangent).collect(),
        indices: mesh.indices.clone(),
        ..Default::default()
    };
    let handle = renderer.upload_mesh(&data);
    let material = renderer.create_material(MaterialDesc::default());
    let mut vertex_world = World::new();
    vertex_world.spawn_bundle((
        Transform::default(),
        ackee_render::MeshRenderer {
            mesh: handle,
            material,
        },
    ));
    vertex_world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    vertex_world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        light(),
    ));
    renderer.render_world(&vertex_world).unwrap();
    let vertex_frame = renderer.read_pixels().unwrap();
    for (raster, virtual_frame) in &virtual_frames {
        level_zero_matches(*raster, virtual_frame, &vertex_frame);
    }
}

fn level_zero_matches(
    raster: VirtualRasterPath,
    virtual_frame: &ackee_asset::ImageData,
    vertex_frame: &ackee_asset::ImageData,
) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        virtual_frame
            .save_png(dir.join(format!("virtual_level0_{raster:?}.png")))
            .unwrap();
        vertex_frame
            .save_png(dir.join("vertex_level0.png"))
            .unwrap();
        let diff: Vec<u8> = virtual_frame
            .rgba8
            .chunks(4)
            .zip(vertex_frame.rgba8.chunks(4))
            .flat_map(|(a, b)| {
                [
                    a[0].abs_diff(b[0]).saturating_mul(4),
                    a[1].abs_diff(b[1]).saturating_mul(4),
                    a[2].abs_diff(b[2]).saturating_mul(4),
                    255,
                ]
            })
            .collect();
        ackee_asset::ImageData {
            width: virtual_frame.width,
            height: virtual_frame.height,
            rgba8: diff,
        }
        .save_png(dir.join(format!("level0_diff_{raster:?}.png")))
        .unwrap();
    }

    let total: u64 = virtual_frame
        .rgba8
        .chunks(4)
        .zip(vertex_frame.rgba8.chunks(4))
        .map(|(a, b)| {
            a[..3]
                .iter()
                .zip(&b[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    let error = total as f32 / (virtual_frame.rgba8.len() / 4 * 3) as f32;
    assert!(
        error < 1.0,
        "{raster:?}: the visibility path and the vertex path differ by {error:.3} levels per \
         channel"
    );
}

/// A virtual model casts a shadow: the cascades are selected for and drawn from, so a statue
/// over a floor darkens it.
#[test]
fn a_virtual_model_casts_a_shadow() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "shadow", sphere(40, 56)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    // A floor under the statue, on the vertex path, and a light straight down.
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(1.0, 1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let build = |with_statue: bool| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, -1.6, 0.0).with_scale(Vec3::splat(12.0)),
            ackee_render::MeshRenderer {
                mesh: floor,
                material,
            },
        ));
        if with_statue {
            world.spawn_bundle((
                Transform::default(),
                VirtualMeshRenderer { asset, material },
            ));
        }
        world.spawn_bundle((
            Transform::from_xyz(0.0, 1.5, 5.0).looking_at(Vec3::new(0.0, -1.0, 0.0), Vec3::Y),
            Camera::default(),
        ));
        world.spawn_bundle((
            // Down and towards the camera, so the shadow falls in front of the statue where a
            // frame can see it rather than under it where the statue is in the way.
            Transform::default().looking_at(Vec3::new(0.0, -1.0, 0.9), Vec3::Y),
            DirectionalLight::default(),
        ));
        world
    };

    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let with_statue = build(true);
        settle(&mut renderer, &with_statue);
        assert_drew_with(&renderer, raster);
        let shadowed = renderer.read_pixels().unwrap();
        let stats = renderer.stats();
        let without = build(false);
        renderer.render_world(&without).unwrap();
        let plain = renderer.read_pixels().unwrap();
        if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
            let dir = std::path::PathBuf::from(dir);
            shadowed
                .save_png(dir.join(format!("virtual_shadow_{raster:?}.png")))
                .unwrap();
            plain.save_png(dir.join("virtual_shadow_none.png")).unwrap();
        }
        shadow_falls(raster, &shadowed, &plain, &stats);
    }
}

fn shadow_falls(
    raster: VirtualRasterPath,
    shadowed: &ackee_asset::ImageData,
    plain: &ackee_asset::ImageData,
    stats: &ackee_render::RenderStats,
) {
    // Pixels in the bottom third of the frame are floor: the statue itself is above them, so
    // anything that darkened there is its shadow and not the statue covering the floor.
    let width = shadowed.width as usize;
    let rows = shadowed.height as usize;
    let mut darkened = 0;
    for y in (rows * 3 / 4)..rows {
        for x in 0..width {
            let at = (y * width + x) * 4;
            if plain.rgba8[at] > shadowed.rgba8[at] + 12 {
                darkened += 1;
            }
        }
    }
    assert!(
        darkened > width * rows / 200,
        "{raster:?}: only {darkened} floor pixels darkened: the statue casts no shadow"
    );
    // The cascades pick a cut of their own, coarser than the camera's: a shadow edge is a few
    // texels of blur wide, and detail finer than that is triangles nothing can see.
    assert!(
        stats.vg_shadow_clusters > 0,
        "{raster:?}: the cascades selected no clusters"
    );
}

/// The two rasterizers draw the same picture.
///
/// The traversal sorts its cut into two bins by how large a cluster came out on the screen, and
/// the small one is there because past a certain size a triangle costs more to set up than it
/// covers. Which rasterizer fills it is a setting, and that is deliberate: the hardware
/// pipeline can draw the small bin too, so the compute rasterizer has something to be checked
/// against that is not a screenshot from last week.
///
/// Every part of what a fixed-function rasterizer does for free is under test here — the fill
/// rule, the winding, the depth it interpolates, the id it resolves ties with — because the
/// same clusters go through both paths and anything either does differently is a difference in
/// the frame.
#[test]
fn the_compute_rasterizer_draws_what_the_hardware_draws() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "software", sphere(48, 64)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let world = world(&mut renderer, asset, 3.0);
    // The hardware half of the comparison is whichever raster draws the large bin, and the
    // small bin too when the compute rasterizer is off: both are held to it.
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        compute_matches_hardware(&mut renderer, &world, raster);
    }
}

fn compute_matches_hardware(renderer: &mut Renderer, world: &World, raster: VirtualRasterPath) {
    let mut frames = Vec::new();
    let mut software_clusters = 0;
    for software_raster in [true, false] {
        renderer.set_virtual_geometry(VirtualSettings {
            software_raster,
            ..renderer.virtual_geometry_settings()
        });
        settle(renderer, world);
        assert_drew_with(renderer, raster);
        if software_raster {
            software_clusters = renderer.stats().vg_clusters_software;
        }
        frames.push(renderer.read_pixels().unwrap());
    }
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        frames[0]
            .save_png(dir.join(format!("virtual_software_{raster:?}.png")))
            .unwrap();
        frames[1]
            .save_png(dir.join(format!("virtual_hardware_{raster:?}.png")))
            .unwrap();
    }
    // A sphere three metres away is most of a screen of clusters a few pixels across, so this
    // is not a test that quietly passes because nothing took the compute path.
    assert!(
        software_clusters > 0,
        "{raster:?}: no cluster came out small enough for the compute rasterizer"
    );

    let total: u64 = frames[0]
        .rgba8
        .chunks(4)
        .zip(frames[1].rgba8.chunks(4))
        .map(|(a, b)| {
            a[..3]
                .iter()
                .zip(&b[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    let error = total as f32 / (frames[0].rgba8.len() / 4 * 3) as f32;
    // Not byte for byte: the two disagree along a silhouette, where a pixel centre falls on the
    // edge of a triangle and the two fill rules round it differently. A statue's worth of those
    // is a fraction of a level averaged over the frame; a rasterizer that had the winding or
    // the depth wrong would be tens.
    assert!(
        error < 1.0,
        "{raster:?}: the compute rasterizer and the hardware one differ by {error:.3} levels \
         per channel"
    );
}

/// The pre-pass sees a virtual model, so everything built on it does.
///
/// Ambient occlusion, the reflections and the temporal filter all read a depth-and-motion
/// pre-pass, and a virtual model has nothing to draw into one: the cut was chosen and
/// rasterized at the top of the frame. So the pre-pass reads the visibility buffer instead,
/// one full-screen pass per material, and writes the depth, the velocity and the shading
/// normal that pass would have written.
///
/// Ambient occlusion is the observable: a statue standing on a floor darkens the floor where
/// it meets it, which needs the statue's depth in the pre-pass and nothing else. Without it a
/// statue is a hole in every screen-space effect — no occlusion, no reflection, and a temporal
/// filter reprojecting last frame by a velocity of zero, which is a smear.
#[test]
fn the_pre_pass_sees_a_virtual_model() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "prepass", sphere(40, 56)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(1.0, 1.0));
    let material = renderer.create_material(MaterialDesc::default());
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        pre_pass_sees(&mut renderer, asset, floor, material, raster);
    }
}

fn pre_pass_sees(
    renderer: &mut Renderer,
    asset: ackee_core::Handle<VirtualMesh>,
    floor: ackee_core::Handle<ackee_render::GpuMesh>,
    material: ackee_core::Handle<ackee_render::Material>,
    raster: VirtualRasterPath,
) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -1.0, 0.0).with_scale(Vec3::splat(12.0)),
        ackee_render::MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    let statue = world.spawn_bundle((
        Transform::default(),
        VirtualMeshRenderer { asset, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.6, 4.0).looking_at(Vec3::new(0.0, -0.4, 0.0), Vec3::Y),
        Camera::default(),
    ));
    // Ambient only: a shadow would darken the same floor, and then the test would not be
    // about the pre-pass.
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(0.0, -1.0, 0.0), Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.45; 3],
            shadows: false,
            ..Default::default()
        },
    ));

    let settings = |renderer: &mut Renderer, ao: Option<ackee_render::AmbientOcclusion>| {
        renderer.set_post_settings(ackee_render::PostSettings {
            bloom_intensity: 0.0,
            ambient_occlusion: ao,
            ..Default::default()
        });
    };
    settings(renderer, None);
    settle(renderer, &world);
    assert_drew_with(renderer, raster);
    let plain = renderer.read_pixels().unwrap();
    settings(
        renderer,
        Some(ackee_render::AmbientOcclusion {
            radius: 0.8,
            intensity: 1.5,
        }),
    );
    settle(renderer, &world);
    let occluded = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        plain
            .save_png(dir.join(format!("virtual_ao_off_{raster:?}.png")))
            .unwrap();
        occluded
            .save_png(dir.join(format!("virtual_ao_on_{raster:?}.png")))
            .unwrap();
    }

    // The bottom quarter of the frame is floor, with the statue standing above it: any pixel
    // there that darkened was occluded by geometry the pre-pass only knows about through the
    // visibility buffer.
    let darkened = |a: &ackee_asset::ImageData, b: &ackee_asset::ImageData| {
        a.rgba8
            .chunks(4)
            .zip(b.rgba8.chunks(4))
            .filter(|(off, on)| off[0] > on[0] + 8)
            .count()
    };
    let pixels = (plain.width * plain.height) as usize;
    let shaded = darkened(&plain, &occluded);
    assert!(
        shaded > pixels / 400,
        "{raster:?}: only {shaded} pixels darkened: the statue is not in the pre-pass"
    );

    // And it is the statue doing it. The same floor on its own is open ground, which ambient
    // occlusion has nothing to darken — so what darkened above was occluded by geometry the
    // pre-pass knows about only through the visibility buffer.
    world.despawn(statue);
    settle(renderer, &world);
    let floor_occluded = renderer.read_pixels().unwrap();
    settings(renderer, None);
    settle(renderer, &world);
    let floor_plain = renderer.read_pixels().unwrap();
    let alone = darkened(&floor_plain, &floor_occluded);
    assert!(
        alone < pixels / 4000,
        "{alone} pixels of open floor darkened on their own"
    );
}

/// Closing on a statue changes the cut continuously: no pops.
///
/// This is what the group bounding spheres are for. The error is projected against the sphere of
/// the *group* a cluster came out of rather than the cluster's own, so every cluster a group
/// produced reaches the same expand-or-draw verdict at the same distance — a group swaps for its
/// children all at once, and the swap is by construction a change of less than the error
/// setting. Get it wrong and a cut takes one child of a group beside the coarse parent of its
/// sibling: a crack, and a visible jump the frame it closes.
///
/// Measuring it needs care, because the frame is *supposed* to change: the camera walks in from
/// sixty metres to two in five-per-cent steps and the statue grows by five per cent a step. So
/// the same walk is made twice — once at a pixel of error and once at an error so fine the cut
/// is the source mesh at every distance and no LOD decision is ever taken — and the two series
/// of frame-to-frame changes are compared. What the fine walk shows is the step; anything the
/// coarse walk has on top of it is the cut moving.
#[test]
fn the_cut_changes_without_popping() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "pops", sphere(56, 72)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };

    let walk = |renderer: &mut Renderer, error: f32| {
        renderer.set_virtual_geometry(VirtualSettings {
            error,
            ..renderer.virtual_geometry_settings()
        });
        let mut changes = Vec::new();
        let mut previous: Option<ackee_asset::ImageData> = None;
        let mut distance = 60.0f32;
        while distance > 2.0 {
            let world = world(renderer, asset, distance);
            // Two frames and a wait on the streamer: a page arriving is a change of its own,
            // and this is about the cut rather than about the reads.
            renderer.render_world(&world).unwrap();
            renderer.finish_virtual_streaming();
            renderer.render_world(&world).unwrap();
            let frame = renderer.read_pixels().unwrap();
            if let Some(previous) = previous {
                let total: u64 = frame
                    .rgba8
                    .chunks(4)
                    .zip(previous.rgba8.chunks(4))
                    .map(|(a, b)| {
                        a[..3]
                            .iter()
                            .zip(&b[..3])
                            .map(|(p, q)| u64::from(p.abs_diff(*q)))
                            .sum::<u64>()
                    })
                    .sum();
                changes.push(total as f32 / (frame.rgba8.len() / 4 * 3) as f32);
            }
            previous = Some(frame);
            distance *= 0.95;
        }
        changes
    };

    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let coarse = walk(&mut renderer, 1.0);
        assert_drew_with(&renderer, raster);
        let fine = walk(&mut renderer, 1e-4);
        no_pops(raster, &coarse, &fine);
    }
}

fn no_pops(raster: VirtualRasterPath, coarse: &[f32], fine: &[f32]) {
    assert_eq!(coarse.len(), fine.len());
    let (excess, step) = coarse
        .iter()
        .zip(fine)
        .enumerate()
        .map(|(step, (a, b))| (a - b, step))
        .fold(
            (f32::MIN, 0),
            |worst, next| {
                if next.0 > worst.0 { next } else { worst }
            },
        );

    // A cut that always covers the surface and always within a pixel of it leaves nothing on
    // top of the step itself: the worst step measures 0.06 levels over the fine walk's, which
    // is measurement noise. A group swapping for children that did not match it would put tens
    // of levels there, in one step and nowhere else.
    assert!(
        excess < 1.0,
        "{raster:?}: step {step} of closing in changed by {excess:.2} levels per channel more \
         than the same step of a cut that never moves"
    );
}

/// A Downlevel device refuses the DAG, which is what sends a virtual model to its proxy.
///
/// The fallback itself lives in `ackee_engine`: `mesh_source` resolves a virtual model to the
/// `<model>.proxy` cooked beside it, and `attach_mesh` puts an ordinary `MeshRenderer` on the
/// entity when the renderer will not take the asset. This is the hinge those turn on — the
/// renderer says no, once, rather than every path downstream having to ask what tier it is on.
#[test]
fn a_downlevel_device_has_no_cluster_path() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: nothing to take away below the Full tier");
        return;
    }
    assert!(
        upload(&mut renderer, "downlevel", sphere(40, 56)).is_some(),
        "the Full tier takes the asset"
    );
    renderer.set_tier(Tier::Downlevel).unwrap();
    assert!(
        upload(&mut renderer, "downlevel", sphere(40, 56)).is_none(),
        "a Downlevel device has no resident page buffer and must refuse the asset"
    );
}

/// How alike two visibility buffers are: the share of pixels holding the same cluster, triangle
/// and instance, and how many pixels one drew and the other left empty.
fn compare_visibility(a: &[[u32; 2]], b: &[[u32; 2]]) -> (f64, usize) {
    assert_eq!(a.len(), b.len(), "the visibility buffers are the same size");
    let same = a.iter().zip(b).filter(|(p, q)| p == q).count();
    let coverage = a
        .iter()
        .zip(b)
        .filter(|(p, q)| (p[0] == 0) != (q[0] == 0))
        .count();
    (same as f64 / a.len() as f64, coverage)
}

/// The mean absolute difference between two frames, in 8-bit levels per colour channel.
fn mean_error(a: &ackee_asset::ImageData, b: &ackee_asset::ImageData) -> f32 {
    let total: u64 = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .map(|(p, q)| {
            p[..3]
                .iter()
                .zip(&q[..3])
                .map(|(x, y)| u64::from(x.abs_diff(*y)))
                .sum::<u64>()
        })
        .sum();
    total as f32 / (a.rgba8.len() / 4 * 3) as f32
}

/// A statue over a floor under a shadowing sun: the camera's raster and the cascades both draw
/// clusters, so a frame compared between two rasters compares both.
fn lit_world(
    renderer: &mut Renderer,
    asset: ackee_core::Handle<VirtualMesh>,
) -> (World, ackee_ecs::Entity) {
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(1.0, 1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -1.2, 0.0).with_scale(Vec3::splat(12.0)),
        ackee_render::MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    let statue = world.spawn_bundle((
        Transform::default(),
        VirtualMeshRenderer { asset, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 3.6).looking_at(Vec3::new(0.0, -0.3, 0.0), Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.3, -1.0, 0.6), Vec3::Y),
        DirectionalLight::default(),
    ));
    (world, statue)
}

/// The mesh raster writes the visibility buffer the vertex raster writes, bit for bit.
///
/// Both fetch a vertex with the same `vg_vertex` and place it with the same product of the same
/// matrices, emit the same triangles in the same winding, and write the same ids — so the
/// rasterizer should be handed the same thing and resolve every pixel the same way. What could
/// still differ is a tie: two triangles at exactly one depth at one pixel, drawn in a different
/// order. The traversal appends a bin's clusters in whatever order its threads arrive, so the
/// vertex path itself does not promise the order from one frame to the next either.
///
/// The frames are compared too, shadows included, because the cascades are drawn by the same
/// two paths and the visibility buffer says nothing about them.
#[test]
fn the_mesh_raster_draws_what_the_vertex_raster_draws() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full || !renderer.caps().mesh_shaders {
        eprintln!("skipping: the mesh raster needs the Full tier and mesh shaders");
        return;
    }
    let Some(asset) = upload(&mut renderer, "mesh_raster", sphere(56, 72)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let (world, _) = lit_world(&mut renderer, asset);
    let mut drawn = Vec::new();
    for raster in [
        VirtualRasterPath::Vertex,
        VirtualRasterPath::Mesh,
        VirtualRasterPath::MeshAmplified,
    ] {
        set_raster(&mut renderer, raster);
        settle(&mut renderer, &world);
        assert_drew_with(&renderer, raster);
        let frame = renderer.read_pixels().unwrap();
        let (_, _, ids) = renderer.read_visibility().expect("a visibility buffer");
        if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
            frame
                .save_png(std::path::PathBuf::from(dir).join(format!("raster_{raster:?}.png")))
                .unwrap();
        }
        drawn.push((raster, frame, ids, renderer.stats()));
    }
    let (_, vertex_frame, vertex_ids, vertex_stats) = &drawn[0];
    let covered = vertex_ids.iter().filter(|id| id[0] != 0).count();
    assert!(
        covered * 10 > vertex_ids.len(),
        "the statue covers only {covered} of {} pixels",
        vertex_ids.len()
    );
    assert!(
        vertex_stats.vg_shadow_clusters > 0,
        "the cascades drew no clusters"
    );
    for (raster, frame, ids, _) in &drawn[1..] {
        let (same, coverage) = compare_visibility(vertex_ids, ids);
        let error = mean_error(vertex_frame, frame);
        eprintln!(
            "{raster:?} against Vertex: {:.4}% of ids identical, {coverage} pixels covered by one \
             and not the other, frames {error:.4} levels apart",
            same * 100.0
        );
        // Bit for bit, measured so on Vulkan and on D3D12 (RTX 4070): the plan allowed 99.9% of
        // the ids and 0.05 levels, and the rasters came out identical, so that is what is held.
        assert!(
            ids == vertex_ids,
            "{raster:?}: only {:.3}% of the visibility buffer matches the vertex raster's ({coverage} pixels drawn by one raster and empty in the other)",
            same * 100.0
        );
        assert!(
            frame.rgba8 == vertex_frame.rgba8,
            "{raster:?}: the frame is {error:.4} levels from the vertex raster's"
        );
    }
}

/// A bin wider than one row of the mesh grid is drawn whole.
///
/// A mesh dispatch counts at most `max_mesh_workgroups_per_dimension` workgroups a dimension,
/// and a bin can hold more clusters than that, so `cs_vg_mesh_args` lays a bin out in rows and
/// a workgroup finds its cluster by its row and column. Rows of three make the statue's bin a
/// grid of many rows with a partial last one, which is the arithmetic that has to be right —
/// and rows of three task batches (192 clusters each) do the same for the amplified path.
#[test]
fn a_bin_wider_than_one_dispatch_row_is_drawn_whole() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full || !renderer.caps().mesh_shaders {
        eprintln!("skipping: the mesh raster needs the Full tier and mesh shaders");
        return;
    }
    let Some(asset) = upload(&mut renderer, "wide_bin", sphere(160, 200)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    // The source mesh, so the bin is every level-zero cluster facing the camera.
    renderer.set_virtual_geometry(VirtualSettings {
        error: 1e-4,
        ..renderer.virtual_geometry_settings()
    });
    let world = world(&mut renderer, asset, 3.0);
    set_raster(&mut renderer, VirtualRasterPath::Mesh);
    settle(&mut renderer, &world);
    let (_, _, whole) = renderer.read_visibility().expect("a visibility buffer");
    // Both bins: a cluster of this sphere is small on the screen, and the small bin is drawn
    // by the same raster when the compute rasterizer is off.
    let clusters = renderer.stats().vg_clusters;
    assert!(
        clusters > 3 * 64 * 2,
        "{clusters} clusters do not span three rows of task batches"
    );
    renderer.set_mesh_row_width(Some(3));
    for raster in [VirtualRasterPath::Mesh, VirtualRasterPath::MeshAmplified] {
        set_raster(&mut renderer, raster);
        settle(&mut renderer, &world);
        assert_drew_with(&renderer, raster);
        let (_, _, rows) = renderer.read_visibility().expect("a visibility buffer");
        let (same, coverage) = compare_visibility(&whole, &rows);
        eprintln!(
            "{raster:?} in rows of 3 against one row: {:.4}% identical, {coverage} pixels \
             covered by one and not the other",
            same * 100.0
        );
        assert!(
            rows == whole,
            "{raster:?} in rows of three drew a different statue: {:.3}% identical, {coverage} \
             pixels covered by one alone",
            same * 100.0
        );
    }
    renderer.set_mesh_row_width(None);
}

/// A virtual model under an appearance override's opacity dithers the same on both rasters:
/// the visibility buffer keeps the cells the override keeps, and its shadow thins with it.
#[test]
fn a_dithered_virtual_model_looks_the_same_on_both_rasters() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "dithered", sphere(48, 64)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let (mut world, statue) = lit_world(&mut renderer, asset);
    let whole = {
        settle(&mut renderer, &world);
        renderer.read_pixels().unwrap()
    };
    world
        .insert(
            statue,
            Appearance {
                opacity: 0.5,
                ..Appearance::PLAIN
            },
        )
        .unwrap();
    let mut rasters = rasters(&renderer);
    if renderer.caps().mesh_shaders {
        // A dithering frame keeps off the task variants and draws through the plain mesh path.
        rasters.push(VirtualRasterPath::MeshAmplified);
    }
    let mut frames = Vec::new();
    for raster in rasters {
        set_raster(&mut renderer, raster);
        settle(&mut renderer, &world);
        let stats = renderer.stats();
        assert_eq!(
            stats.vg_raster_mesh,
            raster != VirtualRasterPath::Vertex && renderer.caps().mesh_shaders,
            "{raster:?}"
        );
        assert!(
            !stats.vg_raster_amplified,
            "{raster:?}: a dithering frame drew through the task stage"
        );
        let frame = renderer.read_pixels().unwrap();
        let (_, _, ids) = renderer.read_visibility().expect("a visibility buffer");
        if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
            frame
                .save_png(std::path::PathBuf::from(dir).join(format!("dithered_{raster:?}.png")))
                .unwrap();
        }
        frames.push((raster, frame, ids));
    }
    let (_, vertex_frame, vertex_ids) = &frames[0];
    // Half the statue's pixels show the floor through it: the dither is there at all.
    let through = mean_error(&whole, vertex_frame);
    assert!(
        through > 1.0,
        "the dithered statue is {through:.3} levels from the whole one: no dither"
    );
    for (raster, frame, ids) in &frames[1..] {
        let (same, coverage) = compare_visibility(vertex_ids, ids);
        let error = mean_error(vertex_frame, frame);
        eprintln!(
            "dithered {raster:?} against Vertex: {:.4}% of ids identical, {coverage} pixels \
             covered by one alone, frames {error:.4} levels apart",
            same * 100.0
        );
        assert!(
            ids == vertex_ids && frame.rgba8 == vertex_frame.rgba8,
            "dithered {raster:?}: {:.3}% of ids identical, frames {error:.4} levels apart",
            same * 100.0
        );
    }
}

/// `VirtualRasterPath` picks the mesh raster where the device has mesh shaders and the vertex
/// raster where it has not, whatever it asks for — and the frame's statistics say which drew.
#[test]
fn the_raster_path_follows_the_caps() {
    use ackee_render::RasterPath;
    for (asked, with, without) in [
        (
            VirtualRasterPath::Auto,
            RasterPath::Mesh,
            RasterPath::Vertex,
        ),
        (
            VirtualRasterPath::Vertex,
            RasterPath::Vertex,
            RasterPath::Vertex,
        ),
        (
            VirtualRasterPath::Mesh,
            RasterPath::Mesh,
            RasterPath::Vertex,
        ),
        (
            VirtualRasterPath::MeshAmplified,
            RasterPath::MeshAmplified,
            RasterPath::Vertex,
        ),
    ] {
        assert_eq!(asked.resolve(true), with, "{asked:?} with mesh shaders");
        assert_eq!(asked.resolve(false), without, "{asked:?} without");
    }
    assert_eq!(
        VirtualSettings::default().raster,
        VirtualRasterPath::Auto,
        "the default follows the device"
    );

    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let Some(asset) = upload(&mut renderer, "caps", sphere(40, 56)) else {
        panic!("the renderer would not take the asset on a Full tier");
    };
    let world = world(&mut renderer, asset, 3.0);
    eprintln!("mesh shaders: {}", renderer.caps().mesh_shaders);
    for raster in [
        VirtualRasterPath::Auto,
        VirtualRasterPath::Vertex,
        VirtualRasterPath::Mesh,
        VirtualRasterPath::MeshAmplified,
    ] {
        set_raster(&mut renderer, raster);
        settle(&mut renderer, &world);
        assert_drew_with(&renderer, raster);
        assert!(renderer.stats().vg_clusters > 0, "{raster:?} drew nothing");
    }
}
