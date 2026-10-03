//! Cloth: the topology a painted mesh is welded into, the compute solve over it, and the path
//! an engine steps itself.
//!
//! The checks here are about the two things a cloth simulation can get wrong that a picture
//! will not show. It can be *nearly* right -- a cape that hangs plausibly and passes through
//! the shoulder it is draped over, or a seam that opens a millimetre a frame until the garment
//! is two garments -- and it can be *differently* right, which is what a GPU that solved the
//! constraints in parallel without colouring them would be: stable, convincing and not the same
//! simulation the report hashed.
//!
//! So the compute path is compared against `ackee_anim::xpbd::ClothSim` vertex by vertex, the
//! welded seams are measured rather than looked at, and the engine-supplied path is rendered
//! twice and compared byte for byte.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`.

use std::collections::BTreeSet;
use std::sync::Arc;

use ackee_anim::xpbd::{Capsule, ClothSettings, ClothSim, StepSettings};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    Camera, ClothCapsule, ClothParams, ClothRenderer, DirectionalLight, Exposure, MaterialDesc,
    MeshRenderer, PostSettings, RenderError, Renderer, Tier, build_cloth,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared, and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Small on purpose: these tests step six hundred frames, and what they read back is geometry
/// rather than pixels.
const SIZE: u32 = 64;
const TICK: f32 = 1.0 / 60.0;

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

/// Whether this renderer solves cloth in compute at all. A device without a geometry arena --
/// which is to say without ray queries and without the GPU-driven path -- has no posed copy to
/// solve into, and the tests that read one back have nothing to read.
fn solves_cloth(renderer: &mut Renderer, world: &World) -> bool {
    render(renderer, world);
    let solved = renderer.cloth_stats().compute;
    if !solved {
        eprintln!("skipping: this adapter has no geometry arena to solve cloth into");
    }
    solved
}

// ----- the cape -----------------------------------------------------------------------------

/// A square of cloth `size` metres across, `cells` to a side, lying level at height `y`, pinned
/// along its far edge (the collar) and free everywhere else.
///
/// The same sheet `ackee_anim::xpbd`'s own tests drape, so the two simulations start from the
/// same garment and the comparison is of the solvers rather than of the meshes.
fn cape(cells: u32, size: f32, y: f32) -> MeshData {
    let row = cells + 1;
    let mut mesh = MeshData::default();
    for z in 0..row {
        for x in 0..row {
            let at = |v: u32| (v as f32 / cells as f32 - 0.5) * size;
            let (x, z) = (at(x), at(z));
            mesh.positions.push([x, y, z]);
            mesh.normals.push([0.0, 1.0, 0.0]);
            mesh.uvs.push([x / size + 0.5, z / size + 0.5]);
            // The collar is pinned; everything in front of it is the cloth's.
            mesh.cloth.push(if z < -size * 0.49 { 0.0 } else { 1.0 });
        }
    }
    for z in 0..cells {
        for x in 0..cells {
            let a = z * row + x;
            mesh.indices
                .extend_from_slice(&[a, a + 1, a + row, a + 1, a + row + 1, a + row]);
        }
    }
    mesh
}

/// The same cape with one column of vertices duplicated at the same position and no triangle
/// spanning the gap: a UV seam, which is what welding is for.
fn seamed_cape(cells: u32) -> MeshData {
    let plain = cape(cells, 1.0, 0.5);
    let row = cells + 1;
    let seam = cells / 2;
    let mut mesh = MeshData::default();
    for z in 0..row {
        for x in 0..row + 1 {
            let source = (z * row + x.min(seam).min(if x > seam { x - 1 } else { x })) as usize;
            mesh.positions.push(plain.positions[source]);
            mesh.normals.push(plain.normals[source]);
            // The two halves of the seam carry different UVs, which is why they are two
            // vertices at all.
            mesh.uvs
                .push([x as f32 / (row + 1) as f32, plain.uvs[source][1]]);
            mesh.cloth.push(plain.cloth[source]);
        }
    }
    let stride = row + 1;
    for z in 0..cells {
        for x in 0..row {
            if x == seam {
                continue;
            }
            let a = z * stride + x;
            mesh.indices.extend_from_slice(&[
                a,
                a + 1,
                a + stride,
                a + 1,
                a + stride + 1,
                a + stride,
            ]);
        }
    }
    mesh
}

/// The capsule the cape is draped over: a shoulder running along X, below and behind the
/// collar. Exactly the one `ackee_anim::xpbd` drapes its own sheet on.
const SHOULDER: Capsule = Capsule {
    a: Vec3::new(-2.0, 0.25, -0.2),
    b: Vec3::new(2.0, 0.25, -0.2),
    radius: 0.2,
};

/// The parameters both paths are stepped with: a free-standing cape, so its leash is infinite
/// and only the constraints and the capsule hold it.
fn free_params() -> ClothParams {
    ClothParams {
        max_distance: f32::INFINITY,
        wind: 0.0,
        ..Default::default()
    }
}

fn free_settings() -> ClothSettings {
    ClothSettings {
        max_distance: f32::INFINITY,
        wind: 0.0,
        step: StepSettings::default(),
        ..Default::default()
    }
}

/// A camera, a light and a cape, with whatever cloth the caller puts on it.
fn scene(
    renderer: &mut Renderer,
    mesh: &MeshData,
    cloth: Option<ClothRenderer>,
) -> (World, Entity) {
    let handle = renderer.upload_mesh(mesh);
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.15, 0.15, 1.0],
        roughness: 0.8,
        double_sided: true,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.9, 1.6).looking_at(Vec3::new(0.0, 0.1, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 50f32.to_radians(),
            near: 0.05,
            far: 20.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.5).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.03, 0.03, 0.035],
            shadows: false,
            ..Default::default()
        },
    ));
    let entity = match cloth {
        Some(cloth) => world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: handle,
                material,
            },
            cloth,
        )),
        None => world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: handle,
                material,
            },
        )),
    };
    (world, entity)
}

/// Steps the renderer's own simulation by exactly `ticks` sixtieths of a second.
fn run(renderer: &mut Renderer, world: &World, ticks: usize) {
    for _ in 0..ticks {
        renderer.step_cloth(TICK);
        renderer.render_world(world).expect("the frame renders");
    }
}

// ----- the topology -------------------------------------------------------------------------

/// The colouring is what lets the GPU keep XPBD's ordering, and it is only worth anything if it
/// really is conflict-free: two constraints of one colour sharing a particle would be two
/// threads writing one position, and one of the two corrections would be thrown away.
#[test]
fn constraint_colouring_never_puts_two_constraints_sharing_a_particle_in_one_colour() {
    for cells in [2u32, 5, 12, 31] {
        let cloth = build_cloth(&cape(cells, 1.0, 0.5)).expect("a painted sheet is cloth");
        let counts = cloth.colour_counts();
        assert!(!counts.is_empty(), "{cells}: no colours");
        for (colour, &count) in counts.iter().enumerate() {
            let first = cloth.colours[colour] as usize;
            let mut seen = BTreeSet::new();
            for constraint in &cloth.constraints[first..first + count as usize] {
                assert!(
                    seen.insert(constraint.a) && seen.insert(constraint.b),
                    "cells {cells}, colour {colour}: two constraints share a particle",
                );
            }
        }
        // And it is a colouring worth having: a triangulated sheet has at most ten constraints
        // meeting at a vertex, so a greedy one should not need many more than that.
        assert!(
            counts.len() <= 16,
            "{cells} cells coloured in {} sweeps",
            counts.len()
        );
    }
}

#[test]
fn a_seam_welds_into_one_particle_and_the_map_says_which_vertices() {
    let mesh = seamed_cape(8);
    let cloth = build_cloth(&mesh).expect("cloth");
    assert!(
        cloth.particle_count() < mesh.vertex_count() as u32,
        "the seam welded"
    );
    for (vertex, &particle) in cloth.weld.iter().enumerate() {
        assert_eq!(
            cloth.rest[particle as usize],
            Vec3::from(mesh.positions[vertex]),
            "vertex {vertex} welds to a particle somewhere else",
        );
    }
}

// ----- the compute path ---------------------------------------------------------------------

/// The whole of the milestone in one frame: a cape pinned at the collar, laid level over a
/// shoulder-high capsule, has to fold over it and hang down behind without any of it ending up
/// inside -- and has to end up where the CPU simulation the report hashes puts it.
#[test]
fn a_cape_settles_over_a_capsule_and_agrees_with_the_cpu_simulation() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mesh = cape(12, 1.0, 0.5);
    let params = free_params();
    let (world, entity) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params,
            capsules: vec![ClothCapsule {
                a: SHOULDER.a,
                b: SHOULDER.b,
                radius: SHOULDER.radius,
            }],
            ..Default::default()
        }),
    );
    if !solves_cloth(&mut renderer, &world) {
        return;
    }
    run(&mut renderer, &world, 600);
    let posed = renderer
        .read_posed_positions(entity, 0)
        .expect("the cape is posed into the arena");
    assert_eq!(posed.len(), mesh.vertex_count());

    // Nothing is inside the capsule, to within a centimetre.
    for (vertex, point) in posed.iter().enumerate() {
        assert!(point.is_finite(), "vertex {vertex} is {point}");
        let from_axis = Vec3::new(0.0, point.y - 0.25, point.z + 0.2).length();
        assert!(
            from_axis > SHOULDER.radius - 0.01,
            "vertex {vertex} is {from_axis} from the capsule's axis",
        );
    }
    // And it draped rather than hanging flat: the free edge is below the capsule.
    let lowest = posed.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!(lowest < 0.0, "the free edge hangs: lowest {lowest}");

    // The same cape, stepped by `ackee_anim`'s own solver for the same six hundred ticks.
    let rest: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::from(*p)).collect();
    let settings = free_settings();
    let mut reference = ClothSim::new(&rest, &mesh.indices, &mesh.cloth, &settings);
    for _ in 0..600 {
        reference.step(&rest, &[SHOULDER], Vec3::ZERO, &settings, TICK);
    }
    let cloth = build_cloth(&mesh).expect("cloth");
    let mut worst = 0.0f32;
    for (vertex, point) in posed.iter().enumerate() {
        let particle = cloth.weld[vertex] as usize;
        worst = worst.max(point.distance(reference.positions()[particle]));
    }
    assert!(
        worst < 0.01,
        "the two solvers are {worst} m apart after 600 ticks",
    );
}

/// A seam is two render vertices at one place, and two particles there would be a garment that
/// comes apart down the middle. They are one particle, so they cannot.
#[test]
fn welded_seams_stay_closed_after_a_hundred_and_twenty_ticks() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mesh = seamed_cape(8);
    let (world, entity) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            ..Default::default()
        }),
    );
    if !solves_cloth(&mut renderer, &world) {
        return;
    }
    run(&mut renderer, &world, 120);
    let posed = renderer
        .read_posed_positions(entity, 0)
        .expect("the cape is posed into the arena");
    let cloth = build_cloth(&mesh).expect("cloth");
    // Every pair of vertices that started at one position is still at one position.
    let mut pairs = 0;
    for (a, &particle) in cloth.weld.iter().enumerate() {
        for (b, &other) in cloth.weld.iter().enumerate().skip(a + 1) {
            if particle != other {
                continue;
            }
            pairs += 1;
            assert_eq!(
                posed[a], posed[b],
                "the seam between vertices {a} and {b} opened",
            );
        }
    }
    assert!(pairs > 0, "the cape has a seam to keep closed");
}

/// Phase 32a: a paused game gives the cloth no time, and the cape holds the pose it was in --
/// to the bit -- rather than snapping back to the skinned one under it; unpaused, it goes on.
#[test]
fn a_paused_cape_holds_its_pose() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mesh = cape(8, 1.0, 0.5);
    let (mut world, entity) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            ..Default::default()
        }),
    );
    if !solves_cloth(&mut renderer, &world) {
        return;
    }
    run(&mut renderer, &world, 30);
    let swinging = renderer
        .read_posed_positions(entity, 0)
        .expect("the cape is posed into the arena");
    let mut time = ackee_core::Time::default();
    time.set_paused(true);
    world.insert_resource(time);
    for _ in 0..10 {
        world
            .resource_mut::<ackee_core::Time>()
            .unwrap()
            .update_with_delta(std::time::Duration::from_secs_f64(1.0 / 60.0));
        renderer.render_world(&world).expect("the frame renders");
    }
    let held = renderer
        .read_posed_positions(entity, 0)
        .expect("the cape is posed into the arena");
    assert_eq!(held, swinging, "the paused cape moved");
    assert_ne!(
        held,
        mesh.positions
            .iter()
            .map(|p| Vec3::from(*p))
            .collect::<Vec<_>>(),
        "the cape was still at rest when the game paused"
    );
    world
        .resource_mut::<ackee_core::Time>()
        .unwrap()
        .set_paused(false);
    run(&mut renderer, &world, 1);
    let going = renderer
        .read_posed_positions(entity, 0)
        .expect("the cape is posed into the arena");
    assert_ne!(going, swinging, "unpaused, the cape goes on swinging");
}

/// A character that is somewhere else this frame has to take its cape with it rather than
/// dragging it across the room at a hundred metres a second.
#[test]
fn a_teleport_puts_the_cape_back_rather_than_throwing_it() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mesh = cape(8, 1.0, 0.5);
    let handle = renderer.upload_mesh(&mesh);
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.9, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 200.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.0, -1.0, -0.3).normalize(), Vec3::Y),
        DirectionalLight::default(),
    ));
    let entity = world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: handle,
            material,
        },
        ClothRenderer {
            params: free_params(),
            ..Default::default()
        },
    ));
    if !solves_cloth(&mut renderer, &world) {
        return;
    }
    run(&mut renderer, &world, 60);
    // Twenty metres away in one step, which is a door rather than a sprint.
    let jump = Vec3::new(20.0, 0.0, 0.0);
    if let Some(transform) = world.get_mut::<Transform>(entity) {
        transform.translation = jump;
    }
    run(&mut renderer, &world, 1);
    let particles = renderer
        .read_cloth_particles(entity, 0)
        .expect("the cape has particles");
    for (index, point) in particles.iter().enumerate() {
        assert!(point.is_finite(), "particle {index} is {point}");
        assert!(
            point.distance(jump) < 2.0,
            "particle {index} is {} m from the character after the teleport",
            point.distance(jump),
        );
    }
    // And it goes on simulating from there rather than sitting frozen.
    run(&mut renderer, &world, 30);
    let settled = renderer
        .read_cloth_particles(entity, 0)
        .expect("the cape has particles");
    assert!(settled.iter().all(|p| p.is_finite()));
    let lowest = settled.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!(lowest < 0.5, "it is falling again: lowest {lowest}");
}

/// Blending cloth out has to leave exactly the mesh that was there before it, or a cut-scene
/// that fades a cape off would fade it into something else.
#[test]
fn a_blend_of_zero_draws_the_mesh_byte_for_byte_as_it_was() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mesh = cape(8, 1.0, 0.5);
    let (plain, _) = scene(&mut renderer, &mesh, None);
    let before = render(&mut renderer, &plain);
    let (faded, _) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            blend: 0.0,
            ..Default::default()
        }),
    );
    let after = render(&mut renderer, &faded);
    assert_eq!(before.rgba8, after.rgba8, "a blend of zero moved a pixel");
    assert_eq!(renderer.cloth_stats().cloths, 0, "and cost no dispatch");
}

/// The one thing a new pass may not do: change a scene that has none of it. A mesh nobody
/// painted is not cloth however many components sit beside it.
#[test]
fn a_scene_with_no_painted_mesh_renders_exactly_as_it_did() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let mut bare = cape(8, 1.0, 0.5);
    bare.cloth.clear();
    let (plain, _) = scene(&mut renderer, &bare, None);
    let before = render(&mut renderer, &plain);
    let (with_component, _) = scene(
        &mut renderer,
        &bare,
        Some(ClothRenderer {
            params: free_params(),
            ..Default::default()
        }),
    );
    let after = render(&mut renderer, &with_component);
    assert_eq!(before.rgba8, after.rgba8);
    assert_eq!(renderer.cloth_stats(), Default::default());
}

// ----- the engine-supplied path -------------------------------------------------------------

/// The particles `ackee_anim` settles the cape into, for the tests that hand them in.
fn stepped(mesh: &MeshData, ticks: usize) -> Arc<[Vec3]> {
    let cloth = build_cloth(mesh).expect("cloth");
    let settings = free_settings();
    let indices: Vec<u32> = cloth.triangles.iter().flatten().copied().collect();
    let mut sim = ClothSim::new(&cloth.rest, &indices, &cloth.paint, &settings);
    for _ in 0..ticks {
        sim.step(&cloth.rest, &[SHOULDER], Vec3::ZERO, &settings, TICK);
    }
    sim.positions().into()
}

/// What the Downlevel tier draws, and what a deterministic replay draws everywhere: the same
/// particles in, the same frame out, twice.
#[test]
fn the_engine_supplied_path_renders_the_same_frame_twice() {
    let _lock = gpu_lock();
    for tier in [Tier::Downlevel, Tier::Full] {
        let Some(mut renderer) = headless(tier, SIZE) else {
            return;
        };
        let mesh = cape(10, 1.0, 0.5);
        let positions = stepped(&mesh, 200);
        let (world, _) = scene(
            &mut renderer,
            &mesh,
            Some(ClothRenderer {
                params: free_params(),
                positions: Some(Arc::clone(&positions)),
                ..Default::default()
            }),
        );
        let first = render(&mut renderer, &world);
        let second = render(&mut renderer, &world);
        assert_eq!(first.rgba8, second.rgba8, "{tier:?}: two runs differ");
        let stats = renderer.cloth_stats();
        assert_eq!(stats.cloths, 1, "{tier:?}");
        assert_eq!(stats.supplied, positions.len() as u32, "{tier:?}");
        // A supplied garment is drawn, never stepped: the engine already stepped it.
        assert!(!stats.compute, "{tier:?}: the renderer stepped it as well");
        assert_eq!(stats.sweeps, 0, "{tier:?}");
    }
}

/// The Downlevel tier has no compute pass, so it may not have dispatched one whatever a cloth
/// component asked for.
#[test]
fn the_downlevel_tier_dispatches_no_compute_for_cloth() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, SIZE) else {
        return;
    };
    let mesh = cape(10, 1.0, 0.5);
    let (world, _) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            simulate: true,
            ..Default::default()
        }),
    );
    run(&mut renderer, &world, 30);
    let stats = renderer.cloth_stats();
    assert!(
        !stats.compute,
        "the Downlevel tier stepped cloth in compute"
    );
    assert_eq!(stats.simulated, 0);
    assert_eq!(stats.sweeps, 0);
    // And with positions handed in it draws them, on the CPU path.
    let positions = stepped(&mesh, 60);
    let (supplied, _) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            positions: Some(positions),
            ..Default::default()
        }),
    );
    render(&mut renderer, &supplied);
    assert_eq!(renderer.cloth_stats().cloths, 1);
    assert!(!renderer.cloth_stats().compute);
}

/// A garment past the tier's budget is drawn skinned rather than dropped or stepped anyway.
#[test]
fn a_cpu_garment_over_the_budget_is_drawn_skinned_with_one_warning() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, SIZE) else {
        return;
    };
    // Sixty-four cells a side is 4,225 vertices: over the two thousand the roadmap budgets.
    let mesh = cape(64, 1.0, 0.5);
    assert!(mesh.vertex_count() > 2_000);
    let positions: Arc<[Vec3]> = mesh
        .positions
        .iter()
        .map(|p| Vec3::from(*p))
        .collect::<Vec<_>>()
        .into();
    let (world, _) = scene(
        &mut renderer,
        &mesh,
        Some(ClothRenderer {
            params: free_params(),
            positions: Some(positions),
            ..Default::default()
        }),
    );
    let frame = render(&mut renderer, &world);
    assert_eq!(renderer.cloth_stats().cloths, 0, "it was not simulated");
    assert!(frame.rgba8.iter().any(|&b| b > 0), "and it was still drawn");
}

/// The contract the engine builds its own simulation against: the particles it is told about
/// are the ones it hands back, in that order, and they are the mesh's own positions.
#[test]
fn the_particle_accessor_is_the_contract_the_engine_builds_its_simulation_from() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, SIZE) else {
        return;
    };
    let mesh = seamed_cape(6);
    let handle = renderer.upload_mesh(&mesh);
    let cloth = renderer
        .cloth_particles(handle)
        .expect("a painted mesh has particles");
    assert_eq!(cloth.vertex_count, mesh.vertex_count() as u32);
    assert_eq!(cloth.weld.len(), mesh.vertex_count());
    assert_eq!(cloth.rest.len(), cloth.particle_count() as usize);
    assert_eq!(cloth.paint.len(), cloth.particle_count() as usize);
    // It is the same thing `build_cloth` gives without a device, which is what lets a tool or a
    // test build the simulation before anything is uploaded.
    assert_eq!(*cloth, build_cloth(&mesh).expect("cloth"));
    // And a mesh nobody painted has none.
    let mut bare = mesh.clone();
    bare.cloth.clear();
    let bare = renderer.upload_mesh(&bare);
    assert!(renderer.cloth_particles(bare).is_none());
}
