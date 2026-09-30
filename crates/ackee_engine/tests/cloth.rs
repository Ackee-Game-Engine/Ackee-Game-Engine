//! Cloth in a running world: the garment a character's side-car names, the cloth a scene puts
//! on an entity of its own, and the simulation that keeps both on the body.
//!
//! The figure is `ackee_asset::test_human`, written into a scratch asset directory as a `.glb`
//! the way `tests/hair.rs` does it, so the tests meet the model through the importer. Its
//! `Clothes` primitive carries `_CLOTH` paint below the waist and none above it, which is a
//! garment of exactly the shape these tests are about: pinned at the bodice, free at the hem.
//!
//! Everything is headless but the last test: cloth is simulation, and a headless world takes the
//! CPU path by itself, which is the path that has anything to say.

use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::asset::{ModelData, export_glb};
use ackee_engine::cloth::{ClothCounters, ClothSimulation, update_cloth};
use ackee_engine::core::{FixedTime, math::Vec3};
use ackee_engine::game::{GameReport, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::simulation::set_wind;
use ackee_engine::vfs;

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

/// The primitive the figure's clothes are, and so the `part` a garment on them is named by:
/// `Clothes` is the sixth primitive, and the parts are everything after the first.
const CLOTHES_PART: Option<usize> = Some(4);

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cloth")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&human())).unwrap();
    std::fs::write(dir.join("models/flag.glb"), export_glb(&flag())).unwrap();
    dir
}

/// A square metre of cloth with no skeleton at all, hung from its top edge: one primitive named
/// `Flag`, painted 0 along the top row and 1 along the bottom one.
///
/// A body is what makes the leash hard to check -- a particle pressed into a capsule is put back
/// on its surface *after* the leash has had its say, which is the one thing allowed to take it
/// further than its paint would. A flag has no body, so the leash is the only thing acting and
/// can be checked exactly.
fn flag() -> ModelData {
    const CELLS: u32 = 8;
    let mut mesh = ackee_engine::prelude::MeshData::default();
    for row in 0..=CELLS {
        for column in 0..=CELLS {
            let at = |v: u32| v as f32 / CELLS as f32;
            mesh.positions.push([at(column) - 0.5, -at(row), 0.0]);
            mesh.normals.push([0.0, 0.0, 1.0]);
            mesh.uvs.push([at(column), at(row)]);
            mesh.cloth.push(at(row));
        }
    }
    let stride = CELLS + 1;
    for row in 0..CELLS {
        for column in 0..CELLS {
            let a = row * stride + column;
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
    ModelData {
        primitives: vec![ackee_engine::asset::Primitive {
            mesh,
            material: None,
            transform: Mat4::IDENTITY.to_cols_array_2d(),
            name: Some("Flag".into()),
            variant_materials: Vec::new(),
        }],
        ..Default::default()
    }
}

/// The figure, coarse (these tests count particles, not triangles).
fn human() -> ModelData {
    test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    })
}

/// A cloth side-car naming the figure's `Clothes` mesh, with parameters nothing else would
/// produce by accident.
fn write_side_car(dir: &Path) {
    std::fs::write(
        dir.join("hero.cloth.ron"),
        r#"(regions: [(
            mesh: "Clothes",
            stiffness: 0.8,
            bending: 0.3,
            damping: 0.02,
            max_distance: 0.08,
            self_collision: false,
            wind: 1.5,
        )])"#,
    )
    .unwrap();
}

/// A character file naming the model and whatever cloth side-cars are given.
fn write_character(dir: &Path, cloth: &str) {
    std::fs::write(
        dir.join("hero.character.ron"),
        format!("(model: \"models/human.glb\", cloth: [{cloth}])"),
    )
    .unwrap();
}

/// The scene every test but one spawns: a figure wearing the side-car's garment.
const HERO: &str =
    r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#;

fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

/// One fixed tick of the parts of the schedule these tests care about, in the order the
/// schedule runs them: the animators sample, the hair follows the pose, then the cloth does.
fn step(world: &mut World) {
    ackee_engine::animation::update_animations_fixed(world, STEP);
    ackee_engine::hair::update_hair(world);
    update_cloth(world);
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// A capsule of the figure's generated ragdoll, in world space.
///
/// Worked out here rather than taken from the engine, so that the two are not the same
/// arithmetic checking itself: the ragdoll is generated from the model's own skeleton, its bone
/// is found by name, and the segment is placed by the joint's pose and the entity's transform.
fn ragdoll_capsule(world: &World, entity: Entity, bone: &str) -> (Vec3, Vec3, f32) {
    let skeleton = human().skeleton.expect("the figure is skinned");
    let ragdoll = ackee_ragdoll::generate(&skeleton, None, &Default::default())
        .expect("the figure is a humanoid");
    let desc = ragdoll
        .bones
        .iter()
        .find(|b| b.bone == bone)
        .unwrap_or_else(|| panic!("the ragdoll gives `{bone}` a body"));
    let (half, radius) = match desc.shape {
        ackee_ragdoll::RagdollShape::Capsule {
            half_height,
            radius,
        } => (Vec3::Y * half_height, radius),
        ackee_ragdoll::RagdollShape::Sphere { radius } => (Vec3::ZERO, radius),
        ackee_ragdoll::RagdollShape::Box { .. } => panic!("`{bone}` is a box, not a limb"),
    };
    let [x, y, z] = desc.rotation.map(f32::to_radians);
    let along = Quat::from_euler(ackee_engine::core::math::EulerRot::XYZ, x, y, z) * half;
    let offset = Vec3::from(desc.offset);
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(bone).expect("a joint");
    let global = animator.skeleton().global_poses(&animator.final_pose())[index];
    let place = entity_matrix(world, entity) * global;
    (
        place.transform_point3(offset - along),
        place.transform_point3(offset + along),
        radius,
    )
}

/// How far `point` is from a capsule's axis.
fn from_axis(point: Vec3, a: Vec3, b: Vec3) -> f32 {
    let axis = b - a;
    let t = match axis.length_squared() > 0.0 {
        true => ((point - a).dot(axis) / axis.length_squared()).clamp(0.0, 1.0),
        false => 0.0,
    };
    point.distance(a + axis * t)
}

/// Where the entity is, as everything that reads a pose out of the simulation works it out.
fn entity_matrix(world: &World, entity: Entity) -> Mat4 {
    let t = world.get::<Transform>(entity).copied().unwrap_or_default();
    Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation)
}

#[test]
fn cloth_attaches_to_the_mesh_the_side_car_names_with_the_parameters_it_gives() {
    let dir = scratch("side-car");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");
    step(&mut world);

    let cloth = world.get::<ClothSimulation>(hero).expect("a simulation");
    assert_eq!(cloth.mesh(), "Clothes", "the primitive the side-car named");
    assert_eq!(cloth.part(), CLOTHES_PART);
    assert_eq!(
        cloth.owner(),
        hero,
        "it is posed by the character's skeleton"
    );
    assert!(cloth.simulated() && cloth.on_cpu(), "{cloth:?}");

    // The numbers came out of the file rather than out of the defaults.
    let params = cloth.params();
    assert_eq!(params.stiffness, 0.8);
    assert_eq!(params.bending, 0.3);
    assert_eq!(params.max_distance, 0.08);
    assert_eq!(params.wind, 1.5);
    // Everything the side-car has nothing to say about is the renderer's own.
    let defaults = ackee_engine::render::ClothParams::default();
    assert_eq!(params.substeps, defaults.substeps);
    assert_eq!(params.iterations, defaults.iterations);
    assert_eq!(params.gravity, defaults.gravity);
    // The side-car counts velocity lost per tick and the solver counts what is kept per second.
    assert!(
        (params.damping - 0.98f32.powf(60.0)).abs() < 1e-6,
        "{}",
        params.damping,
    );

    // The garment is the welded paint, pinned at the bodice and free at the hem.
    assert!(cloth.particle_count() > 0);
    assert_eq!(cloth.positions().len(), cloth.particle_count());
    assert_eq!(cloth.skinned().len(), cloth.particle_count());
    let paint = cloth.paint();
    assert!(paint.contains(&0.0), "the bodice is pinned");
    assert!(paint.iter().any(|&w| w > 0.9), "the hem is free");

    // And what it is is in the report, under the character's name and the mesh's.
    for _ in 0..10 {
        step(&mut world);
    }
    let report = GameReport::capture(&world);
    assert_eq!(report.cloth.keys().collect::<Vec<_>>(), ["Hero/Clothes"]);
    assert!(report.cloth.values().all(|&hash| hash != 0));
    assert!(
        report.to_json().contains("\"cloth\""),
        "{}",
        report.to_json()
    );
}

/// A mesh with `_CLOTH` paint and no side-car at all is still cloth: the paint is what turns
/// the simulation on, and the side-car only says how.
#[test]
fn a_painted_mesh_with_no_side_car_simulates_on_the_defaults() {
    let dir = scratch("no-side-car");
    write_character(&dir, "");
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");
    step(&mut world);

    let cloth = world.get::<ClothSimulation>(hero).expect("a simulation");
    assert_eq!(cloth.mesh(), "Clothes");
    assert_eq!(
        cloth.params(),
        ackee_engine::render::ClothParams {
            damping: 0.98f32.powf(60.0),
            // Not the renderer's four: a garment is kept twelve millimetres off the capsules
            // that stand in for the body under it (`GARMENT_CLEARANCE` in cloth.rs says why).
            collision_margin: 0.012,
            ..Default::default()
        },
        "the defaults the side-car reference gives",
    );
    assert!(cloth.simulated());
}

/// Cloth on an entity that is not a character: the same figure's model, the same painted
/// primitive, named by its part rather than by a side-car.
#[test]
fn an_entity_wears_cloth_without_being_a_character() {
    let dir = scratch("entity-cloth");
    let mut world = world_with(
        &dir,
        r#"(entities: [(
            name: Some("Banner"),
            mesh: Some(Gltf("models/human.glb")),
            cloth: Some((part: Some(4), params: (stiffness: 0.5, max_distance: 0.3))),
        )])"#,
    );
    let banner = named(&world, "Banner");
    step(&mut world);

    let cloth = world.get::<ClothSimulation>(banner).expect("a simulation");
    assert_eq!(cloth.part(), CLOTHES_PART);
    assert_eq!(cloth.params().stiffness, 0.5);
    assert_eq!(cloth.params().max_distance, 0.3);
    // An entity's own cloth is that entity's name in the report, as an entity's own groom is.
    let report = GameReport::capture(&world);
    assert_eq!(report.cloth.keys().collect::<Vec<_>>(), ["Banner"]);
}

/// A scene with no cloth reports exactly what it always did: the `cloth` map is left out of the
/// JSON, as `ragdolls`, `poses` and `hair` are.
#[test]
fn a_world_without_cloth_reports_the_bytes_it_always_did() {
    let dir = scratch("no-cloth");
    let mut world = world_with(
        &dir,
        r#"(entities: [(name: Some("Box"), mesh: Some(Cube))])"#,
    );
    step(&mut world);
    let report = GameReport::capture(&world);
    assert!(report.cloth.is_empty());
    assert!(!report.to_json().contains("cloth"), "{}", report.to_json());
    assert!(world.resource::<ClothCounters>().is_none(), "nothing ran");
}

/// Pinned particles are exactly where skinning puts them, every tick; painted ones stay within
/// their own paint's share of `max_distance` of it.
///
/// On the flag, which has no body: a particle pressed into a capsule is put back on its surface
/// *after* the leash has had its say, so a garment over a ragdoll is the one case where the leash
/// is not the last word, and the rule is better stated where nothing else is acting.
#[test]
fn pinned_particles_sit_on_the_skin_and_painted_ones_stay_on_their_leash() {
    let dir = scratch("leash");
    const LEASH: f32 = 0.25;
    let mut world = world_with(
        &dir,
        &format!(
            r#"(environment: (wind: Some((4.0, 0.0, 2.0))), entities: [(
                name: Some("Flag"),
                transform: (translation: (0.0, 3.0, 0.0)),
                mesh: Some(Gltf("models/flag.glb")),
                cloth: Some((params: (max_distance: {LEASH}))),
            )])"#
        ),
    );
    let flag = named(&world, "Flag");
    assert!(
        world.get::<Animator>(flag).is_none(),
        "the flag has no skeleton, so nothing pushes its particles about",
    );

    for tick in 0..180 {
        // Swaying on its pole: centimetres a tick, which is travel rather than a cut.
        if let Some(transform) = world.get_mut::<Transform>(flag) {
            transform.translation.x = (tick as f32 * STEP).sin() * 0.5;
        }
        step(&mut world);
        let cloth = world.get::<ClothSimulation>(flag).expect("a simulation");
        let (points, skinned, paint) = (cloth.positions(), cloth.skinned(), cloth.paint());
        assert_eq!(points.len(), skinned.len());
        for particle in 0..points.len() {
            let strayed = points[particle].distance(skinned[particle]);
            if paint[particle] == 0.0 {
                assert_eq!(
                    points[particle], skinned[particle],
                    "tick {tick}: a pinned particle left the skin",
                );
                continue;
            }
            assert!(
                strayed <= paint[particle] * LEASH + 1e-4,
                "tick {tick}: particle {particle} strayed {strayed} on a paint of {}",
                paint[particle],
            );
        }
        assert!(points.iter().all(|p| p.is_finite()), "tick {tick}");
    }
    // And it is doing something: a flag that never left its pole would pass the above.
    let cloth = world.get::<ClothSimulation>(flag).expect("a simulation");
    let hung = (0..cloth.particle_count())
        .map(|p| cloth.positions()[p].distance(cloth.skinned()[p]))
        .fold(0.0f32, f32::max);
    assert!(
        hung > 0.05,
        "the free edge blows away from the pole: {hung}"
    );
}

/// The same two promises on a character, where the body is what a particle is pressed against:
/// the bodice is exactly on the skin, and the hem is on its leash plus however far the ragdoll
/// had to push it out of a limb.
#[test]
fn a_garment_is_pinned_at_the_bodice_and_leashed_at_the_hem() {
    let dir = scratch("garment");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");

    for tick in 0..180 {
        if let Some(transform) = world.get_mut::<Transform>(hero) {
            transform.translation = Vec3::new(0.0, 0.0, -1.5 * tick as f32 * STEP);
        }
        step(&mut world);
        let cloth = world.get::<ClothSimulation>(hero).expect("a simulation");
        let (points, skinned, paint) = (cloth.positions(), cloth.skinned(), cloth.paint());
        for particle in 0..points.len() {
            if paint[particle] == 0.0 {
                assert_eq!(
                    points[particle], skinned[particle],
                    "tick {tick}: a pinned particle left the skin",
                );
            }
        }
        // The figure's ragdoll is a little fatter than the clothes over it, so the push-out is
        // what decides the worst case rather than the leash. Six centimetres over the leash is
        // the whole of that push -- five of the capsules' own, and the garment's clearance on
        // top -- and is checked so it cannot quietly grow.
        let worst = (0..points.len())
            .map(|p| points[p].distance(skinned[p]) - paint[p] * 0.08)
            .fold(0.0f32, f32::max);
        assert!(worst < 0.06, "tick {tick}: {worst} past the leash");
        assert!(points.iter().all(|p| p.is_finite()), "tick {tick}");
    }
    let cloth = world.get::<ClothSimulation>(hero).expect("a simulation");
    assert!(drift(cloth) > 0.005, "the hem swings away from the skin");
}

/// The garment follows a character walking and turning, and no part of it ends up inside a leg.
#[test]
fn the_cloth_follows_a_walking_character_and_stays_outside_its_legs() {
    let dir = scratch("walking");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");

    for tick in 0..180 {
        // Two metres a second is a brisk walk and a quarter turn over three seconds is a
        // corner. Neither is a teleport.
        let seconds = tick as f32 * STEP;
        if let Some(transform) = world.get_mut::<Transform>(hero) {
            transform.translation = Vec3::new(0.0, 0.0, -2.0 * seconds);
            transform.rotation = Quat::from_rotation_y(seconds * 0.5);
        }
        step(&mut world);

        let legs: Vec<(Vec3, Vec3, f32)> = ["leftLowerLeg", "rightLowerLeg"]
            .iter()
            .map(|bone| ragdoll_capsule(&world, hero, bone))
            .collect();
        let cloth = world.get::<ClothSimulation>(hero).expect("a simulation");
        for (particle, point) in cloth.positions().iter().enumerate() {
            // The first tick is a reset: every particle is put exactly where skinning has it,
            // and the figure's trousers are modelled a little inside its ragdoll's shins. From
            // the tick after that the solver owns them, and a painted one is pushed out. A
            // pinned one never is -- it is on the skin by definition, wherever the skin is.
            if tick == 0 || cloth.paint()[particle] == 0.0 {
                continue;
            }
            for &(a, b, radius) in &legs {
                assert!(
                    from_axis(*point, a, b) > radius - 0.01,
                    "tick {tick}: particle {particle} is {} from a leg of {radius}",
                    from_axis(*point, a, b),
                );
            }
        }
        // And it came with the character rather than staying where the scene put it.
        let here = entity_matrix(&world, hero).w_axis.truncate();
        assert!(
            cloth.positions().iter().all(|p| p.distance(here) < 3.0),
            "tick {tick}: the garment is on the person",
        );
    }
}

/// A cut across the world puts the cloth back on the skin instead of dragging it there.
#[test]
fn a_teleport_puts_the_cloth_back_on_the_skin() {
    let dir = scratch("teleport");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");
    for _ in 0..90 {
        step(&mut world);
    }
    let hanging = drift(world.get::<ClothSimulation>(hero).unwrap());
    assert!(hanging > 0.005, "the hem has settled somewhere: {hanging}");

    if let Some(transform) = world.get_mut::<Transform>(hero) {
        transform.translation = Vec3::new(80.0, 0.0, -40.0);
    }
    step(&mut world);
    assert_eq!(
        drift(world.get::<ClothSimulation>(hero).unwrap()),
        0.0,
        "a teleport is a reset: every particle is exactly where the skin has it",
    );
    // And the tick after it, the cloth is hanging off the new place rather than the old.
    step(&mut world);
    let cloth = world.get::<ClothSimulation>(hero).unwrap();
    assert!(drift(cloth) > 0.0, "it is moving again");
    assert!(
        cloth
            .positions()
            .iter()
            .all(|p| p.distance(Vec3::new(80.0, 0.0, -40.0)) < 3.0),
        "the garment came with the character",
    );
}

/// How far the furthest particle of a garment is from where skinning has it.
fn drift(cloth: &ClothSimulation) -> f32 {
    cloth
        .positions()
        .iter()
        .zip(cloth.skinned())
        .map(|(point, skinned)| point.distance(*skinned))
        .fold(0.0f32, f32::max)
}

/// The wind a scene's environment starts blowing reaches the hem, and `set_wind` moves it.
#[test]
fn the_wind_the_scene_starts_takes_the_hem_downwind() {
    let dir = scratch("wind");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let run = |wind: &str| {
        let mut world = world_with(
            &dir,
            &format!(
                r#"(environment: ({wind}), entities: [
                    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
                ])"#
            ),
        );
        let hero = named(&world, "Hero");
        for _ in 0..180 {
            step(&mut world);
        }
        hem(world.get::<ClothSimulation>(hero).unwrap())
    };
    let still = run("seed: 1");
    let blown = run("wind: Some((30.0, 0.0, 0.0))");
    assert!(
        blown.x > still.x + 0.01,
        "the hem goes downwind: {still} then {blown}",
    );

    // And the resource is what is actually read, so gameplay can change the weather.
    let mut world = world_with(&dir, HERO);
    let hero = named(&world, "Hero");
    set_wind(&mut world, Vec3::new(-30.0, 0.0, 0.0));
    for _ in 0..180 {
        step(&mut world);
    }
    let against = hem(world.get::<ClothSimulation>(hero).unwrap());
    assert!(
        against.x < still.x - 0.01,
        "and upwind the other way: {still} then {against}",
    );
}

/// The mean of the lowest tenth of a garment's particles: its hem.
fn hem(cloth: &ClothSimulation) -> Vec3 {
    let mut points: Vec<Vec3> = cloth.positions().to_vec();
    points.sort_by(|a, b| a.y.total_cmp(&b.y));
    let count = (points.len() / 10).max(1);
    points.iter().take(count).copied().sum::<Vec3>() / count as f32
}

/// Two runs in one process, and two more in processes with different worker counts, produce the
/// same report down to the byte -- cloth hashes and all.
#[test]
fn the_cpu_path_repeats_across_runs_and_across_thread_counts() {
    let dir = scratch("determinism");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    let run = || {
        let mut world = world_with(
            &dir,
            r#"(environment: (cloth: Cpu, wind: Some((2.0, 0.0, -1.0))), entities: [
                (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
            ])"#,
        );
        let hero = named(&world, "Hero");
        for tick in 0..120 {
            if let Some(transform) = world.get_mut::<Transform>(hero) {
                transform.translation = Vec3::new((tick as f32 * 0.03).sin() * 0.4, 0.0, 0.0);
            }
            step(&mut world);
        }
        GameReport::capture(&world)
    };
    let first = run();
    assert_eq!(first.cloth.len(), 1, "{:?}", first.cloth);
    assert!(first.cloth.values().all(|&hash| hash != 0));
    assert_eq!(first, run(), "twice in one process");

    // The same again in a process with one worker. `ackee_core::tasks` reads `ACKEE_THREADS`
    // once per process, so this re-runs the test binary rather than setting the variable here,
    // which is how the hair, graph, physics and script determinism tests do it.
    if std::env::var_os("ACKEE_CLOTH_CHILD").is_some() {
        println!("CLOTH {}", first.to_json().replace('\n', " "));
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "the_cpu_path_repeats_across_runs_and_across_thread_counts",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_CLOTH_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("CLOTH "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("CLOTH ").trim(),
            first.to_json().replace('\n', " ").trim(),
            "with ACKEE_THREADS={threads}",
        );
    }
}

/// A character and its cloth side-car cooked into a pack and spawned out of it, with no loose
/// files anywhere near the world, come out as the same garment.
#[test]
fn a_cooked_pack_spawns_the_cloth_the_loose_files_did() {
    use ackee_engine::cook::{CookOptions, cook_to_file};

    let dir = scratch("pack");
    write_side_car(&dir);
    write_character(&dir, "\"hero.cloth.ron\"");
    std::fs::write(dir.join("level.ron"), HERO).unwrap();

    let loose = {
        let mut world = world_with(&dir, HERO);
        for _ in 0..30 {
            step(&mut world);
        }
        GameReport::capture(&world)
    };
    assert_eq!(loose.cloth.len(), 1);

    let pack = dir.join("out.ackpak");
    cook_to_file(
        &CookOptions {
            root: dir.clone(),
            ..Default::default()
        },
        &pack,
    )
    .unwrap();

    let mount = dir.join("mounted");
    assert!(!mount.exists(), "nothing loose under the mount point");
    vfs::mount(&mount, vfs::Pack::open(&pack).unwrap());
    let text = vfs::read_to_string(mount.join("level.ron")).unwrap();
    let file = SceneFile::parse(&text, &mount.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, &mount).unwrap();
    let hero = named(&world, "Hero");
    assert_eq!(
        world
            .get::<ClothSimulation>(hero)
            .expect("a simulation")
            .params()
            .max_distance,
        0.08,
        "the side-car came through the pack",
    );
    for _ in 0..30 {
        step(&mut world);
    }
    let packed = GameReport::capture(&world);
    vfs::unmount(&mount);
    assert_eq!(packed.cloth, loose.cloth, "a pack is the same cloth");
}

// ----- With a device ----------------------------------------------------------------------

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// With a renderer the garment is drawn as cloth, and -- on a device with a compute simulation
/// -- both of the renderer's solvers are advanced once per fixed tick by one call, with hair on
/// the same character to prove the two are not each making their own.
///
/// Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
/// is set.
#[test]
fn with_a_device_the_garment_is_drawn_and_the_simulations_are_stepped_once_a_tick() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let compute = renderer.caps().compute_shaders && renderer.caps().storage_buffers;
    let dir = scratch("device");
    write_side_car(&dir);
    let groom =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content/humans/hair/bob.ackhair");
    std::fs::create_dir_all(dir.join("hair")).unwrap();
    std::fs::copy(&groom, dir.join("hair/bob.ackhair")).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", cloth: [\"hero.cloth.ron\"], \
         hair: [(groom: \"hair/bob.ackhair\", joint: \"head\")])",
    )
    .unwrap();
    let file = SceneFile::parse(
        r#"(entities: [
            (transform: (translation: (0.0, 1.0, 3.0), look_at: Some((0.0, 1.0, 0.0))),
             camera: Some(())),
            (transform: (rotation: (-45.0, -30.0, 0.0)), directional_light: Some((shadows: false))),
            (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
        ])"#,
        &dir.join("level.ron"),
    )
    .unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();

    let hero = named(&world, "Hero");
    assert!(
        world
            .get::<ackee_engine::render::ClothRenderer>(hero)
            .is_some(),
        "the entity draws its garment as cloth",
    );
    const TICKS: u64 = 8;
    for _ in 0..TICKS {
        step(&mut world);
    }
    let cloth = world
        .resource::<ClothCounters>()
        .copied()
        .unwrap_or_default();
    let hair = world
        .resource::<ackee_engine::hair::HairCounters>()
        .copied()
        .unwrap_or_default();
    assert_eq!(cloth.cloths, 1);
    match compute {
        // One call a tick advances both solvers, and the hair system is the one that makes it.
        true => {
            assert_eq!(hair.gpu_steps, TICKS, "one step per fixed tick");
            assert_eq!(
                cloth.gpu_steps, 0,
                "and the cloth system does not repeat it"
            );
            assert_eq!(cloth.cpu_cloths, 0);
        }
        // A device with no compute pass falls back to the CPU, which is what `Auto` promises.
        false => {
            assert_eq!(hair.gpu_steps + cloth.gpu_steps, 0);
            assert_eq!(cloth.cpu_cloths, 1);
        }
    }

    ackee_scene::hierarchy::propagate_transforms(&mut world);
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    world.insert_resource(renderer);
    let stats = world.resource::<Renderer>().unwrap().cloth_stats();
    assert_eq!(stats.cloths, 1, "the frame drew the garment as cloth");
    assert_eq!(stats.compute, compute, "{stats:?}");
}

/// Every garment the creator's pack ships has to fit inside what a CPU-stepped one carries, or
/// it is drawn skinned wherever there is no compute pass -- headless, on a WebGL2-class device,
/// and in a deterministic build, which is every run that hashes its cloth.
///
/// It lives here rather than in `ackee_character` because it is the one place that can see both
/// sides: the creator must not depend on the renderer, so it counts particles for itself, and
/// this holds its arithmetic to `ackee_render::build_cloth`'s.
#[test]
fn every_garment_the_pack_ships_fits_inside_the_cpu_cloth_budget() {
    use ackee_character::pack::{HumanPack, PackOptions};
    use ackee_engine::render::{MAX_DOWNLEVEL_CLOTH_VERTICES, build_cloth};

    /// What a simulated piece is aimed at: comfortably inside the budget, so that a denser
    /// pack or a finer skirt does not quietly stop simulating.
    const HEADROOM: u32 = 1_600;

    // The pack as it is shipped, not a coarse one: the numbers under test are the numbers in
    // `content/humans`.
    let pack = HumanPack::generate(&PackOptions::default());
    let mut simulated = Vec::new();
    for outfit in pack.outfits.values() {
        for piece in &outfit.pieces {
            let topology = build_cloth(&piece.mesh);
            match (&piece.cloth, topology) {
                (Some(_), Some(topology)) => {
                    let particles = topology.particle_count();
                    assert_eq!(
                        piece.particle_count(),
                        particles as usize,
                        "the creator counts `{}` the way the renderer welds it",
                        piece.name
                    );
                    assert!(
                        particles <= HEADROOM,
                        "`{}` of `{}` is {particles} particles; the CPU path carries \
                         {MAX_DOWNLEVEL_CLOTH_VERTICES} and a piece is aimed at {HEADROOM}",
                        piece.name,
                        outfit.name,
                    );
                    simulated.push(piece.name.clone());
                }
                (Some(_), None) => panic!("`{}` is painted but welds to nothing", piece.name),
                (None, Some(_)) => panic!(
                    "`{}` carries cloth paint but no region asks for it",
                    piece.name
                ),
                (None, None) => {}
            }
        }
    }
    assert_eq!(simulated, ["skirt"], "the dress is the one that hangs");
}
