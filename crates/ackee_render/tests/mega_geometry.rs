//! RTX Mega Geometry's prototype (ADR 0063): that a cluster BLAS built straight from virtual
//! geometry's pages hits the full-resolution surface, and that the proxy the ray scene traces
//! today does not.
//!
//! The comparison is against [`mega_geometry::reference_trace`], a CPU ray cast in `f64` over the
//! same level-0 clusters. The acceleration structures are the driver's, so the test holds them
//! to a tolerance, never to bytes.
//!
//! Skips (passes with a message) when there is no GPU adapter, or when the device has no
//! `VK_NV_cluster_acceleration_structure` (anything but a recent NVIDIA driver on Vulkan),
//! unless `ACKEE_REQUIRE_MEGA_GEOMETRY=1` is set.

use ackee_geometry::{PROXY_ERROR, Part};
use ackee_render::mega_geometry::{self, Hit, Ray, TopLevel};
use ackee_render::{RenderError, Renderer};

const AMPLITUDE: f32 = 0.004;
const FREQUENCY: f32 = 40.0;

fn required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_MEGA_GEOMETRY").is_some()
}

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(32, 32)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// Whether two hits are the same answer: both misses, or both hits within `tolerance` metres.
fn same(a: &Hit, b: &Hit, tolerance: f32) -> bool {
    match (a.is_hit(), b.is_hit()) {
        (true, true) => (a.t - b.t).abs() <= tolerance,
        (false, false) => true,
        _ => false,
    }
}

/// Serializes this file's tests: [`mega_geometry::allow_mega_geometry`] is the process's, and a
/// test making a plain renderer must not see another's asking.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks for RTX Mega Geometry for the renderers made while this is held.
struct Asked;

impl Drop for Asked {
    fn drop(&mut self) {
        mega_geometry::allow_mega_geometry(false);
    }
}

fn ask() -> Asked {
    mega_geometry::allow_mega_geometry(true);
    Asked
}

#[test]
fn cluster_blas_hits_the_full_resolution_surface() {
    let _serial = one_at_a_time();
    // A renderer that did not ask is made exactly as before, with neither extension.
    mega_geometry::allow_mega_geometry(false);
    if std::env::var_os("ACKEE_MEGA_GEOMETRY").is_none() {
        let Some(plain) = headless_renderer() else {
            return;
        };
        assert_eq!(
            mega_geometry::enabled(plain.device()),
            mega_geometry::Enabled::default(),
            "a renderer that did not ask for RTX Mega Geometry has its extensions"
        );
    }

    let _asked = ask();
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let enabled = mega_geometry::enabled(renderer.device());
    if !enabled.clusters {
        let support = mega_geometry::probe(renderer.adapter());
        assert!(
            !required(),
            "ACKEE_REQUIRE_MEGA_GEOMETRY is set and the device has no cluster acceleration \
             structures: {support:?}"
        );
        eprintln!(
            "skipping: no cluster acceleration structures on this device ({})",
            support.reason.as_deref().unwrap_or("not enabled")
        );
        return;
    }

    let mesh = mega_geometry::bumpy_sphere(96, 192, AMPLITUDE, FREQUENCY);
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    let level_zero: Vec<u32> = (0..dag.clusters.len() as u32)
        .filter(|&i| dag.clusters[i as usize].level == 0)
        .collect();
    let rays = mega_geometry::test_rays(64, 4096, AMPLITUDE);
    let cpu = mega_geometry::reference_trace(&dag, &level_zero, &rays);
    assert!(
        cpu.iter().filter(|h| h.is_hit()).count() > rays.len() / 2,
        "the test rays mostly miss the sphere"
    );

    let (device, queue) = (renderer.device(), renderer.queue());
    let clusters =
        mega_geometry::trace_clusters(device, queue, &dag, &level_zero, &rays, TopLevel::Tlas)
            .expect("the cluster BLAS traces");
    assert_eq!(clusters.clusters as usize, level_zero.len());
    assert_eq!(clusters.triangles as usize, mesh.triangle_count());
    assert!(clusters.clas_bytes > 0 && clusters.blas_bytes > 0);

    // Every ray gets the CPU's answer on the full-resolution clusters: the same hit or miss,
    // at the same distance, on the same triangle of the same cluster. A ray through an edge
    // shared by two triangles may name either, so identity is held to 99%.
    let mismatched: Vec<usize> = (0..rays.len())
        .filter(|&i| !same(&cpu[i], &clusters.hits[i], 1e-4))
        .collect();
    assert!(
        mismatched.len() * 1000 <= rays.len(),
        "{} of {} rays disagree with the CPU (first: ray {:?}, cpu {:?}, gpu {:?})",
        mismatched.len(),
        rays.len(),
        mismatched.first().map(|&i| rays[i]),
        mismatched.first().map(|&i| cpu[i]),
        mismatched.first().map(|&i| clusters.hits[i]),
    );
    let both: Vec<usize> = (0..rays.len())
        .filter(|&i| cpu[i].is_hit() && clusters.hits[i].is_hit())
        .collect();
    let identical = both
        .iter()
        .filter(|&&i| {
            cpu[i].geometry == clusters.hits[i].geometry
                && cpu[i].primitive == clusters.hits[i].primitive
        })
        .count();
    assert!(
        identical * 100 >= both.len() * 99,
        "only {identical} of {} hits name the CPU's cluster and triangle",
        both.len()
    );

    // The partitioned TLAS over the same BLAS answers exactly as the TLAS does.
    if enabled.partitioned {
        let partitioned = mega_geometry::trace_clusters(
            device,
            queue,
            &dag,
            &level_zero,
            &rays,
            TopLevel::Partitioned,
        )
        .expect("the partitioned TLAS traces");
        assert_eq!(partitioned.hits, clusters.hits);
    }

    // The proxy the ray scene builds for a virtual mesh today is a centimetre away from the
    // surface, which is more than these bumps: rays skimming the silhouette hit a bump the
    // proxy does not have, or pass a bump the proxy has filled in. The cluster BLAS answers
    // those as the full-resolution surface does.
    let proxy = dag.cut_mesh(PROXY_ERROR);
    assert!(proxy.triangle_count() < mesh.triangle_count() / 4);
    let today = mega_geometry::trace_triangles(device, queue, &proxy, &rays, TopLevel::Tlas)
        .expect("the proxy traces");
    let only_full_resolution: Vec<usize> = (0..rays.len())
        .filter(|&i| cpu[i].is_hit() != today.hits[i].is_hit())
        .collect();
    assert!(
        !only_full_resolution.is_empty(),
        "no ray tells the proxy from the full-resolution surface; the test mesh is too smooth"
    );
    let recovered = only_full_resolution
        .iter()
        .filter(|&&i| same(&cpu[i], &clusters.hits[i], 1e-4))
        .count();
    assert!(
        recovered * 100 >= only_full_resolution.len() * 99,
        "the cluster BLAS answers only {recovered} of the {} rays the proxy gets wrong",
        only_full_resolution.len()
    );
    eprintln!(
        "{} rays: {} off the CPU by more than 0.1 mm, {identical} of {} hits on the CPU's \
         triangle; cluster BLAS {} CLAS, {:.3} + {:.3} ms, {} KiB; proxy wrong on {} rays, the \
         clusters right on {recovered}",
        rays.len(),
        mismatched.len(),
        both.len(),
        clusters.clusters,
        clusters.clas_build_ms,
        clusters.blas_build_ms,
        clusters.bottom_bytes() / 1024,
        only_full_resolution.len(),
    );
}

// ----- The ray scene's clusters (the integration) ------------------------------------------------

const TRACE_WIDTH: u32 = 256;
const TRACE_HEIGHT: u32 = 192;

/// Where the camera stands: 8 cm off the bumpy sphere's +Z point, looking at it, close enough
/// that both the raster's cut and the ray cut are the full-resolution clusters under the patch
/// the rays are fired at.
const EYE: [f32; 3] = [0.0, 0.0, 1.08];

/// A renderer as the tests make one, asking for RTX Mega Geometry and streaming on a schedule.
/// `None` (a skip) without an adapter or without the cluster extension.
fn clustered_renderer() -> Option<Renderer> {
    let _asked = ask();
    let mut renderer = match pollster::block_on(Renderer::headless(TRACE_WIDTH, TRACE_HEIGHT)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return None;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if !renderer.caps().mega_geometry {
        let support = mega_geometry::probe(renderer.adapter());
        assert!(
            !required(),
            "ACKEE_REQUIRE_MEGA_GEOMETRY is set and the renderer has no cluster path: {support:?}"
        );
        eprintln!(
            "skipping: the renderer has no cluster path ({})",
            support.reason.as_deref().unwrap_or("not enabled")
        );
        return None;
    }
    renderer.set_deterministic_streaming(true);
    // The finest cut the pages have, so the patch under the camera is level 0 for the raster
    // and every page the ray cut could want is resident.
    renderer.set_virtual_geometry(ackee_render::VirtualSettings {
        error: 0.05,
        ..Default::default()
    });
    // Traced reflections are what builds the ray scene.
    renderer.set_post_settings(ackee_render::PostSettings {
        reflections: Some(ackee_render::Reflections::default()),
        ..Default::default()
    });
    Some(renderer)
}

/// The test mesh as the renderer uploads an ordinary one.
fn mesh_data(mesh: &ackee_geometry::Mesh) -> ackee_asset::MeshData {
    let mut data = ackee_asset::MeshData {
        positions: mesh.vertices.iter().map(|v| v.position).collect(),
        normals: mesh.vertices.iter().map(|v| v.normal).collect(),
        tangents: mesh.vertices.iter().map(|v| v.tangent).collect(),
        uvs: mesh.vertices.iter().map(|v| v.uv).collect(),
        uvs1: mesh.vertices.iter().map(|v| v.uv1).collect(),
        indices: mesh.indices.clone(),
        ..Default::default()
    };
    data.build_meshlets();
    data
}

/// Cooks the DAG where the VFS reads it, and uploads it with its proxy, as the engine does.
fn upload_virtual(
    renderer: &mut Renderer,
    name: &str,
    dag: &ackee_geometry::VirtualGeometry,
) -> ackee_core::Handle<ackee_render::VirtualMesh> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/mega_geometry")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let asset = dir.join("bumps.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    let proxy = renderer.upload_mesh(&mesh_data(&dag.cut_mesh(PROXY_ERROR)));
    renderer
        .upload_virtual_mesh(&asset, &header, Vec::new(), Some(proxy))
        .expect("a GPU-driven renderer takes virtual geometry")
}

/// The camera, a light and whatever `spawn` adds.
fn scene(spawn: impl FnOnce(&mut ackee_ecs::World)) -> ackee_ecs::World {
    use ackee_scene::Transform;
    let mut world = ackee_ecs::World::new();
    spawn(&mut world);
    world.spawn_bundle((
        Transform::from_xyz(EYE[0], EYE[1], EYE[2])
            .looking_at(ackee_core::math::Vec3::ZERO, ackee_core::math::Vec3::Y),
        ackee_render::Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_at(
            ackee_core::math::Vec3::new(-0.4, -1.0, -0.3),
            ackee_core::math::Vec3::Y,
        ),
        ackee_render::DirectionalLight::default(),
    ));
    world
}

/// Draws until the pages and their CLAS have caught up.
fn settle(renderer: &mut Renderer, world: &ackee_ecs::World) {
    for _ in 0..40 {
        renderer.render_world(world).unwrap();
        renderer.finish_virtual_streaming();
    }
    for _ in 0..3 {
        renderer.render_world(world).unwrap();
    }
}

/// Rays at the patch under the camera: straight down onto it, and skimming across it a few
/// millimetres up, where they clip a bump or pass over it.
fn patch_rays() -> Vec<Ray> {
    let mut rays = Vec::new();
    let across = |i: i32, n: i32, half: f32| (i as f32 / (n - 1) as f32 * 2.0 - 1.0) * half;
    for y in 0..48 {
        for x in 0..48 {
            rays.push(Ray {
                origin: [across(x, 48, 0.04), across(y, 48, 0.04), 1.03],
                tmin: 0.0,
                direction: [0.0, 0.0, -1.0],
                tmax: 0.1,
            });
        }
    }
    for height in 0..32 {
        for row in 0..32 {
            let z = 0.997 + height as f32 / 31.0 * 0.008;
            rays.push(Ray {
                origin: [-0.04, across(row, 32, 0.03), z],
                tmin: 0.0,
                direction: [1.0, 0.0, 0.0],
                tmax: 0.08,
            });
        }
    }
    rays
}

/// Whether a traced hit and a reference hit are the same answer within `tolerance` metres.
fn agrees(traced: &mega_geometry::TracedHit, reference: &Hit, tolerance: f32) -> bool {
    match (traced.is_hit(), reference.is_hit()) {
        (true, true) => (traced.t - reference.t).abs() <= tolerance,
        (false, false) => true,
        _ => false,
    }
}

/// The acceptance test of the integration (ADR 0063, the roadmap's done-when): a virtual
/// model's traced hits come from its full-resolution clusters, through the very functions the
/// reflections, the dynamic probes' rays and the shadow rays at their hits call; they find a
/// detail only the full-resolution mesh has, where the proxy finds nothing; and they match the
/// full triangle BLAS of the same mesh.
#[test]
fn the_ray_scene_traces_a_virtual_model_through_its_clusters() {
    let _serial = one_at_a_time();
    let Some(mut renderer) = clustered_renderer() else {
        return;
    };
    let mesh = mega_geometry::bumpy_sphere(96, 192, AMPLITUDE, FREQUENCY);
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    let level_zero: Vec<u32> = (0..dag.clusters.len() as u32)
        .filter(|&i| dag.clusters[i as usize].level == 0)
        .collect();
    let proxy_cut = dag.cut(PROXY_ERROR);
    let rays = patch_rays();
    let full = mega_geometry::reference_trace(&dag, &level_zero, &rays);
    let smooth = mega_geometry::reference_trace(&dag, &proxy_cut, &rays);
    // The rays the proxy answers differently: a bump it has smoothed away.
    let detail: Vec<usize> = (0..rays.len())
        .filter(|&i| full[i].is_hit() != smooth[i].is_hit())
        .collect();
    assert!(
        detail.len() >= 20,
        "only {} rays tell the proxy from the full-resolution surface",
        detail.len()
    );

    let asset = upload_virtual(&mut renderer, "patch", &dag);
    let material = renderer.create_material(ackee_render::MaterialDesc::default());
    let virtual_world = scene(|world| {
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::VirtualMeshRenderer { asset, material },
        ));
    });
    settle(&mut renderer, &virtual_world);
    let stats = renderer.stats().mega_geometry;
    assert!(
        stats.active,
        "the frame did not trace with clusters: {stats:?}"
    );
    assert!(renderer.mega_geometry_active());
    assert_eq!(stats.clustered_instances, 1, "{stats:?}");
    assert_eq!(stats.proxy_instances, 0, "{stats:?}");
    assert!(
        stats.clas > 0 && stats.clas_bytes > 0 && stats.blas_bytes > 0,
        "{stats:?}"
    );
    let clustered = renderer.trace_rays(&rays).expect("the renderer traces");

    // The same model through its proxy, as every other device traces it.
    renderer.set_mega_geometry(false);
    for _ in 0..2 {
        renderer.render_world(&virtual_world).unwrap();
    }
    assert!(!renderer.mega_geometry_active());
    let proxied = renderer.trace_rays(&rays).expect("the renderer traces");
    renderer.set_mega_geometry(true);

    // The full-resolution mesh as an ordinary mesh: the triangle BLAS the ray scene builds.
    let full_mesh = renderer.upload_mesh(&mesh_data(&mesh));
    let triangle_world = scene(|world| {
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::MeshRenderer {
                mesh: full_mesh,
                material,
            },
        ));
    });
    for _ in 0..2 {
        renderer.render_world(&triangle_world).unwrap();
    }
    let triangles = renderer.trace_rays(&rays).expect("the renderer traces");

    // Against the CPU's cast on the full-resolution clusters: the same hit or miss, within a
    // tenth of a millimetre.
    let off_cpu: Vec<usize> = (0..rays.len())
        .filter(|&i| !agrees(&clustered[i], &full[i], 1e-4))
        .collect();
    assert!(
        off_cpu.len() * 1000 <= rays.len(),
        "{} of {} traced rays disagree with the full-resolution surface (first: {:?} traced \
         {:?}, cpu {:?})",
        off_cpu.len(),
        rays.len(),
        off_cpu.first().map(|&i| rays[i]),
        off_cpu.first().map(|&i| clustered[i]),
        off_cpu.first().map(|&i| full[i]),
    );
    // Against the full triangle BLAS of the same mesh, the ray scene's own path.
    let off_triangles = (0..rays.len())
        .filter(|&i| match (clustered[i].is_hit(), triangles[i].is_hit()) {
            (true, true) => (clustered[i].t - triangles[i].t).abs() > 1e-4,
            (a, b) => a != b,
        })
        .count();
    assert!(
        off_triangles * 1000 <= rays.len(),
        "{off_triangles} of {} rays disagree with the full triangle BLAS",
        rays.len()
    );
    // The hit point the shader works out from the cluster's own vertices, read out of its
    // page, is where the ray says it hit: the geometry index found the right cluster and the
    // one-byte indices the right corners.
    for (ray, hit) in rays.iter().zip(&clustered).filter(|(_, hit)| hit.is_hit()) {
        let along = [0, 1, 2].map(|k| ray.origin[k] + ray.direction[k] * hit.t);
        let apart = (0..3)
            .map(|k| (along[k] - hit.position[k]).powi(2))
            .sum::<f32>()
            .sqrt();
        assert!(
            apart < 1e-4,
            "a cluster hit's vertices put it {apart} m from where the ray hit ({hit:?})"
        );
        assert_ne!(
            hit.geometry,
            u32::MAX,
            "a cluster hit without a geometry index"
        );
    }
    // The detail only the full-resolution mesh has: the clusters see it, the proxy does not.
    let found = detail
        .iter()
        .filter(|&&i| agrees(&clustered[i], &full[i], 1e-4))
        .count();
    let missed_by_proxy = detail
        .iter()
        .filter(|&&i| !agrees(&proxied[i], &full[i], 1e-4))
        .count();
    assert!(
        found * 100 >= detail.len() * 99,
        "the clusters answer only {found} of the {} rays at a detail the proxy lacks",
        detail.len()
    );
    assert!(
        missed_by_proxy * 100 >= detail.len() * 90,
        "the proxy path answers {} of the {} detail rays; is it tracing the clusters?",
        detail.len() - missed_by_proxy,
        detail.len()
    );
    eprintln!(
        "{} rays: {} off the CPU, {off_triangles} off the triangle BLAS; {} detail rays, the \
         clusters right on {found}, the proxy wrong on {missed_by_proxy}; {stats:?}",
        rays.len(),
        off_cpu.len(),
        detail.len(),
    );
}

/// Rays straight at the sphere's centre from `eye`, fanned across a patch under it.
fn rays_from(eye: ackee_core::math::Vec3) -> Vec<Ray> {
    use ackee_core::math::Vec3;
    let forward = (-eye).normalize();
    let side = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = side.cross(forward);
    let mut rays = Vec::new();
    for y in 0..32 {
        for x in 0..32 {
            let spread = |i: i32| (i as f32 / 31.0 * 2.0 - 1.0) * 0.3;
            let direction = (forward + side * spread(x) + up * spread(y)).normalize();
            rays.push(Ray {
                origin: eye.to_array(),
                tmin: 0.0,
                direction: direction.to_array(),
                tmax: 1.0,
            });
        }
    }
    rays
}

/// Pages come and go as the camera walks round the model on a budget smaller than the model:
/// every page that leaves takes its CLAS with it and the BLAS over them are rebuilt the same
/// frame, so no hit ever reads a vertex out of a slot another page has moved into. A hit whose
/// own vertices put it where the ray hit is the proof; a stale BLAS over a reused slot would
/// put it anywhere.
#[test]
fn pages_that_leave_take_their_clusters_with_them() {
    use ackee_core::math::Vec3;
    let _serial = one_at_a_time();
    let Some(mut renderer) = clustered_renderer() else {
        return;
    };
    let mesh = mega_geometry::bumpy_sphere(96, 192, AMPLITUDE, FREQUENCY);
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    let level_zero: Vec<u32> = (0..dag.clusters.len() as u32)
        .filter(|&i| dag.clusters[i as usize].level == 0)
        .collect();
    let budget = (dag.pages.len() as u32 / 2).max(dag.root_pages + 4);
    assert!(
        budget < dag.pages.len() as u32,
        "{} pages fit a budget of {budget}",
        dag.pages.len()
    );
    renderer.set_virtual_geometry(ackee_render::VirtualSettings {
        error: 0.05,
        streaming: ackee_render::StreamingSettings {
            page_budget: budget,
            max_pending_reads: 8,
        },
        ..Default::default()
    });
    let asset = upload_virtual(&mut renderer, "walk", &dag);
    let material = renderer.create_material(ackee_render::MaterialDesc::default());
    let mut clustered_frames = 0;
    let mut checked = 0;
    for (step, eye) in [
        Vec3::new(0.0, 0.0, 1.1),
        Vec3::new(1.1, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -1.1),
        Vec3::new(-1.1, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.1),
    ]
    .into_iter()
    .enumerate()
    {
        let mut world = ackee_ecs::World::new();
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::VirtualMeshRenderer { asset, material },
        ));
        world.spawn_bundle((
            ackee_scene::Transform::from_translation(eye).looking_at(Vec3::ZERO, Vec3::Y),
            ackee_render::Camera::default(),
        ));
        world.spawn_bundle((
            ackee_scene::Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
            ackee_render::DirectionalLight::default(),
        ));
        for frame in 0..30 {
            renderer.render_world(&world).unwrap();
            renderer.finish_virtual_streaming();
            let stats = renderer.stats().mega_geometry;
            assert!(
                stats.pages_built + stats.pages_waiting <= budget,
                "step {step} frame {frame}: {} pages held on a budget of {budget}",
                stats.pages_built + stats.pages_waiting
            );
            clustered_frames += usize::from(stats.clustered_instances == 1);
            // Every few frames, mid-stream as well as settled.
            if frame % 5 != 4 {
                continue;
            }
            let rays = rays_from(eye);
            let traced = renderer.trace_rays(&rays).expect("the renderer traces");
            let cpu = mega_geometry::reference_trace(&dag, &level_zero, &rays);
            for (i, (ray, hit)) in rays.iter().zip(&traced).enumerate() {
                assert_eq!(
                    hit.is_hit(),
                    cpu[i].is_hit(),
                    "step {step} frame {frame}: ray {i} hit {hit:?}, cpu {:?}",
                    cpu[i]
                );
                if !hit.is_hit() {
                    continue;
                }
                // No coarser than the proxy, whatever is resident.
                assert!(
                    (hit.t - cpu[i].t).abs() <= 2.0 * PROXY_ERROR,
                    "step {step} frame {frame}: ray {i} {} m off the surface",
                    (hit.t - cpu[i].t).abs()
                );
                let along = [0, 1, 2].map(|k| ray.origin[k] + ray.direction[k] * hit.t);
                let apart = (0..3)
                    .map(|k| (along[k] - hit.position[k]).powi(2))
                    .sum::<f32>()
                    .sqrt();
                assert!(
                    apart < 1e-4,
                    "step {step} frame {frame}: ray {i}'s triangle is {apart} m from its hit \
                     ({hit:?})"
                );
                checked += 1;
            }
        }
    }
    assert!(
        clustered_frames > 100,
        "only {clustered_frames} frames traced the clusters"
    );
    eprintln!("{checked} hits checked over {clustered_frames} clustered frames, budget {budget}");
}

/// The render thread draws with the clusters exactly what the synchronous renderer draws:
/// the pool travels with the frame half, its pages and sizes follow the frame counter, and its
/// raw encoder goes into the thread's submission as it goes into the main thread's.
#[test]
fn a_render_thread_traces_the_clusters_as_a_synchronous_renderer_does() {
    use ackee_core::math::Vec3;
    let _serial = one_at_a_time();
    let run = |pipelined: bool| -> Option<(Vec<ackee_render::PresentedImage>, u32)> {
        let _asked = ask();
        let mut renderer = match pollster::block_on(Renderer::recording(
            &Renderer::create_instance(),
            TRACE_WIDTH,
            TRACE_HEIGHT,
        )) {
            Ok(renderer) => renderer,
            Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
                eprintln!("skipping GPU test: no adapter available ({e})");
                return None;
            }
            Err(e) => panic!("failed to create a renderer: {e}"),
        };
        if !renderer.caps().mega_geometry {
            assert!(
                !required(),
                "ACKEE_REQUIRE_MEGA_GEOMETRY is set and there is no cluster path"
            );
            eprintln!("skipping: the renderer has no cluster path");
            return None;
        }
        renderer.set_deterministic_streaming(true);
        renderer.set_post_settings(ackee_render::PostSettings {
            bloom_intensity: 0.0,
            reflections: Some(ackee_render::Reflections::default()),
            ..Default::default()
        });
        let mesh = mega_geometry::bumpy_sphere(64, 128, AMPLITUDE * 4.0, FREQUENCY / 2.0);
        let dag = ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG");
        let asset = upload_virtual(
            &mut renderer,
            if pipelined { "thread" } else { "sync" },
            &dag,
        );
        let statue = renderer.create_material(ackee_render::MaterialDesc {
            base_color: [0.8, 0.5, 0.3, 1.0],
            ..Default::default()
        });
        let mirror = renderer.create_material(ackee_render::MaterialDesc {
            metallic: 1.0,
            roughness: 0.05,
            ..Default::default()
        });
        let floor = renderer.upload_mesh(&mesh_data(&ackee_geometry::Mesh {
            vertices: [[-4.0, -4.0], [4.0, -4.0], [4.0, 4.0], [-4.0, 4.0]]
                .iter()
                .map(|&[x, z]| ackee_geometry::Vertex {
                    position: [x, -1.05, z],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                })
                .collect(),
            indices: vec![0, 2, 1, 0, 3, 2],
        }));
        let mut world = ackee_ecs::World::new();
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::VirtualMeshRenderer {
                asset,
                material: statue,
            },
        ));
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::MeshRenderer {
                mesh: floor,
                material: mirror,
            },
        ));
        let camera = world.spawn_bundle((
            ackee_scene::Transform::from_xyz(0.0, -0.6, 2.6).looking_at(Vec3::ZERO, Vec3::Y),
            ackee_render::Camera::default(),
        ));
        world.spawn_bundle((
            ackee_scene::Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
            ackee_render::DirectionalLight::default(),
        ));
        renderer.set_pipelined(pipelined).unwrap();
        let mut clustered = 0;
        for frame in 0..24 {
            // The camera comes in, so the cut moves and pages stream while the thread draws.
            let distance = 2.6 - frame as f32 * 0.05;
            *world.get_mut::<ackee_scene::Transform>(camera).unwrap() =
                ackee_scene::Transform::from_xyz(0.0, -0.6, distance)
                    .looking_at(Vec3::ZERO, Vec3::Y);
            renderer.render_world(&world).unwrap();
            renderer.finish_virtual_streaming();
            if !pipelined {
                renderer.present_pending().unwrap();
            }
            clustered += u32::from(renderer.mega_geometry_active());
        }
        renderer.set_pipelined(false).unwrap();
        Some((renderer.take_presented_images(), clustered))
    };
    let Some((synchronous, clustered)) = run(false) else {
        return;
    };
    let Some((pipelined, _)) = run(true) else {
        return;
    };
    assert!(
        clustered >= 20,
        "only {clustered} frames traced the clusters"
    );
    assert_eq!(synchronous.len(), pipelined.len());
    for (i, (a, b)) in synchronous.iter().zip(&pipelined).enumerate() {
        assert!(
            a.image.rgba8 == b.image.rgba8,
            "present {i} differs on the render thread"
        );
    }
    eprintln!(
        "{} presents identical pipelined and not, {clustered} of them traced through clusters",
        synchronous.len()
    );
}
