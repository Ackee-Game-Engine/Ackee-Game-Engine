//! Strand hair in a running world: the grooms a character wears, the groom a scene puts on an
//! entity of its own, and the simulation that keeps them on the head.
//!
//! The figure is `ackee_asset::test_human`, written into a scratch asset directory as a `.glb`
//! the way `tests/characters.rs` does it, so the tests meet the model through the importer.
//! The grooms are a ring of strands grown round the figure's own head joint (the ones the
//! repository ships are grown on the character creator's base, whose scalp is somewhere else
//! entirely) and, where what is being tested is the loading rather than the motion,
//! `content/humans/hair/bob.ackhair` copied in as it is.
//!
//! Everything is headless but the last test: hair is simulation, and a headless world takes
//! the CPU path by itself, which is the path that has anything to say.

use std::path::{Path, PathBuf};

use ackee_character::ackhair::{self, Groom};
use ackee_engine::animation::Animator;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::asset::{ModelData, export_glb};
use ackee_engine::core::{FixedTime, math::Vec3};
use ackee_engine::game::{GameReport, spawn_scene};
use ackee_engine::hair::{HairCounters, HairSimulation, Wind, grooms_of, update_hair};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::vfs;

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

/// Points a groom's strands are resampled to, as the renderer defines it.
const POINTS: usize = ackee_engine::render::HAIR_POINTS;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/hair")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("hair")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&human())).unwrap();
    dir
}

/// The figure, coarse (these tests count strands, not triangles).
fn human() -> ModelData {
    test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
    })
}

/// A ring of `strands` strands standing out from the origin of the head joint, each of eight
/// points three centimetres apart.
///
/// In the head joint's space, which is the space an `.ackhair` is in: the first point of every
/// strand is a tenth of a metre out, which puts it just outside the skull the generated ragdoll
/// gives the figure, and the strand runs outwards and up from there.
fn ring(strands: u32) -> Groom {
    let mut groom = Groom {
        name: "ring".into(),
        children: 2,
        ..Default::default()
    };
    for strand in 0..strands {
        let angle = strand as f32 / strands as f32 * std::f32::consts::TAU;
        let out = Vec3::new(angle.cos(), 0.35, angle.sin()).normalize();
        groom.first_point.push(groom.positions.len() as u32);
        for k in 0..POINTS {
            groom
                .positions
                .push((out * (0.1 + k as f32 * 0.03)).to_array());
        }
    }
    groom
}

/// Writes a groom into the scratch directory and gives back its path relative to it.
fn write_groom(dir: &Path, name: &str, groom: &Groom) -> String {
    let file = format!("hair/{name}.ackhair");
    std::fs::write(dir.join(&file), ackhair::encode(groom)).unwrap();
    file
}

/// One of the grooms the repository ships, copied in as it is.
fn copy_shipped_groom(dir: &Path, name: &str) -> String {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../content/humans/hair")
        .join(name);
    let file = format!("hair/{name}");
    std::fs::copy(&source, dir.join(&file))
        .unwrap_or_else(|e| panic!("cannot copy `{}`: {e}", source.display()));
    file
}

/// A character file naming the model and whatever `hair` entries are given.
fn write_character(dir: &Path, hair: &str) {
    std::fs::write(
        dir.join("hero.character.ron"),
        format!("(model: \"models/human.glb\", hair: [{hair}])"),
    )
    .unwrap();
}

fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

/// One fixed tick of the parts of the schedule these tests care about: the animators sample,
/// then the hair follows the pose they came to.
fn step(world: &mut World) {
    ackee_engine::animation::update_animations_fixed(world, STEP);
    update_hair(world);
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// A joint's model-space transform in the animator's final pose.
fn joint_matrix(world: &World, entity: Entity, joint: &str) -> Mat4 {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    animator.skeleton().global_poses(&animator.final_pose())[index]
}

/// Where the entity is, as everything that reads a pose out of the simulation works it out.
fn entity_matrix(world: &World, entity: Entity) -> Mat4 {
    let t = world.get::<Transform>(entity).copied().unwrap_or_default();
    Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation)
}

/// The radius of the skull the generated ragdoll gives the figure, for the tests that ask
/// whether a strand went through it. Worked out here rather than taken from the engine, so
/// that the two are not the same arithmetic checking itself.
fn skull_radius() -> f32 {
    let skeleton = human().skeleton.expect("the figure is skinned");
    let ragdoll = ackee_ragdoll::generate(&skeleton, None, &Default::default())
        .expect("the figure is a humanoid");
    let head = ragdoll
        .bones
        .iter()
        .find(|bone| bone.bone == "head")
        .expect("the ragdoll gives the head a body");
    match head.shape {
        ackee_ragdoll::RagdollShape::Sphere { radius } => radius,
        ackee_ragdoll::RagdollShape::Capsule { radius, .. } => radius,
        ackee_ragdoll::RagdollShape::Box { half_extents } => half_extents[0].min(half_extents[2]),
    }
}

#[test]
fn a_character_wears_every_groom_it_names_and_only_the_hair_of_them_swings() {
    let dir = scratch("two-grooms");
    let bob = copy_shipped_groom(&dir, "bob.ackhair");
    let brows = copy_shipped_groom(&dir, "brows.ackhair");
    write_character(
        &dir,
        &format!("(groom: \"{bob}\", joint: \"head\"), (groom: \"{brows}\", joint: \"head\")"),
    );
    let mut world = world_with(
        &dir,
        r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#,
    );
    let hero = named(&world, "Hero");
    let grooms = grooms_of(&world, hero);
    assert_eq!(grooms.len(), 2, "one entity per groom");
    assert!(
        !grooms.contains(&hero),
        "a character's grooms are children of it, not the character itself",
    );
    step(&mut world);

    let head = world
        .get::<Animator>(hero)
        .unwrap()
        .joint_index("head")
        .unwrap();
    for &groom in &grooms {
        let hair = world.get::<HairSimulation>(groom).expect("a simulation");
        assert_eq!(hair.owner(), hero, "it rides the character's skeleton");
        assert_eq!(hair.joint(), Some(head), "and the head of it");
        assert!(hair.guide_count() > 0, "the groom has strands");
        assert_eq!(
            ackee_scene::hierarchy::parent(&world, groom),
            Some(hero),
            "and it is parented to the character",
        );
    }
    let swinging: Vec<&str> = grooms
        .iter()
        .filter_map(|&g| world.get::<HairSimulation>(g))
        .filter(|hair| hair.simulated())
        .map(HairSimulation::groom)
        .collect();
    assert_eq!(swinging, [bob.as_str()], "brows hold their groomed shape");

    // The one that swings is the one the report can speak for.
    for _ in 0..10 {
        step(&mut world);
    }
    let report = GameReport::capture(&world);
    assert_eq!(
        report.hair.keys().collect::<Vec<_>>(),
        ["Hero/bob"],
        "{:?}",
        report.hair,
    );
}

#[test]
fn an_entity_wears_a_groom_without_being_a_character() {
    let dir = scratch("entity-hair");
    let groom = write_groom(&dir, "ring", &ring(12));
    let mut world = world_with(
        &dir,
        &format!(
            r#"(entities: [
                (name: Some("Wig"),
                 mesh: Some(Gltf("models/human.glb")),
                 hair: Some((groom: "{groom}", joint: Some("head")))),
                (name: Some("Stand"), hair: Some((groom: "{groom}"))),
            ])"#
        ),
    );
    let wig = named(&world, "Wig");
    let stand = named(&world, "Stand");
    assert_eq!(grooms_of(&world, wig), [wig], "on the entity itself");
    step(&mut world);

    let hair = world.get::<HairSimulation>(wig).expect("a simulation");
    assert_eq!(hair.groom(), groom);
    assert_eq!(
        hair.joint(),
        world.get::<Animator>(wig).unwrap().joint_index("head"),
    );
    assert_eq!(hair.guide_count(), 12);
    // A groom that names no joint is rooted to the entity, which is what a wig on a stand
    // wants and what an entity with no skeleton at all can have.
    let plain = world.get::<HairSimulation>(stand).expect("a simulation");
    assert_eq!(plain.joint(), None);
    assert!(plain.simulated());

    let report = GameReport::capture(&world);
    assert_eq!(report.hair.len(), 2);
    assert!(report.hair.contains_key("Wig") && report.hair.contains_key("Stand"));
}

/// A scene with no hair reports exactly what it always did: the `hair` map is left out of the
/// JSON, as `ragdolls` and `poses` are.
#[test]
fn a_world_without_hair_reports_the_bytes_it_always_did() {
    let dir = scratch("no-hair");
    let mut world = world_with(
        &dir,
        r#"(entities: [(name: Some("Hero"), mesh: Some(Gltf("models/human.glb")))])"#,
    );
    step(&mut world);
    let report = GameReport::capture(&world);
    assert!(report.hair.is_empty());
    assert!(!report.to_json().contains("hair"), "{}", report.to_json());
}

/// The roots stay on the scalp while the character walks and turns, the strands trail behind
/// it, and nothing goes through the skull.
#[test]
fn strands_follow_a_walking_turning_character_and_stay_outside_its_head() {
    let dir = scratch("walking");
    let groom = write_groom(&dir, "ring", &ring(16));
    write_character(&dir, &format!("(groom: \"{groom}\", joint: \"head\")"));
    let mut world = world_with(
        &dir,
        r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#,
    );
    let hero = named(&world, "Hero");
    let hair = grooms_of(&world, hero)[0];
    let radius = skull_radius();

    let mut trailed = 0.0f32;
    for tick in 0..180 {
        // Walking forward and turning: two metres a second is a brisk walk, and a quarter turn
        // over three seconds is a corner. Neither is a teleport.
        let seconds = tick as f32 * STEP;
        if let Some(transform) = world.get_mut::<Transform>(hero) {
            transform.translation = Vec3::new(0.0, 0.0, -2.0 * seconds);
            transform.rotation = Quat::from_rotation_y(seconds * 0.5);
        }
        step(&mut world);

        let head = entity_matrix(&world, hero) * joint_matrix(&world, hero, "head");
        let hair = world.get::<HairSimulation>(hair).expect("a simulation");
        let (rest, points) = (hair.rest(), hair.positions());
        assert_eq!(points.len(), rest.len());
        for guide in 0..hair.guide_count() {
            let root = points[guide * POINTS];
            let wanted = head.transform_point3(rest[guide * POINTS]);
            assert!(
                root.distance(wanted) < 1e-4,
                "tick {tick}: a root left the scalp by {}",
                root.distance(wanted),
            );
            let tip = points[guide * POINTS + POINTS - 1];
            let groomed = head.transform_point3(rest[guide * POINTS + POINTS - 1]);
            trailed = trailed.max(tip.distance(groomed));
            // The skull is a ball at the head joint; every point of every strand has to be
            // outside it, root and all.
            for k in 0..POINTS {
                let point = points[guide * POINTS + k];
                let from_centre = point.distance(head.transform_point3(Vec3::ZERO));
                assert!(
                    from_centre > radius - 0.005,
                    "tick {tick}: a point is {from_centre} from the head's centre, \
                     inside a skull of {radius}",
                );
            }
        }
        assert!(points.iter().all(|p| p.is_finite()), "tick {tick}");
    }
    assert!(
        trailed > 0.01,
        "the strands lag behind the head they hang off: {trailed}",
    );
}

/// A cut across the world puts the strands back on the scalp instead of dragging them there.
#[test]
fn a_teleport_puts_the_strands_back_rather_than_whipping_them_across_the_world() {
    let dir = scratch("teleport");
    let groom = write_groom(&dir, "ring", &ring(12));
    write_character(&dir, &format!("(groom: \"{groom}\", joint: \"head\")"));
    let mut world = world_with(
        &dir,
        r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#,
    );
    let hero = named(&world, "Hero");
    let hair = grooms_of(&world, hero)[0];
    for _ in 0..60 {
        step(&mut world);
    }
    // Hanging, well away from where it was groomed.
    let hanging = {
        let sim = world.get::<HairSimulation>(hair).unwrap();
        let head = entity_matrix(&world, hero) * joint_matrix(&world, hero, "head");
        drift(sim, head)
    };
    assert!(
        hanging > 0.005,
        "the strands have settled somewhere: {hanging}"
    );

    if let Some(transform) = world.get_mut::<Transform>(hero) {
        transform.translation = Vec3::new(80.0, 0.0, -40.0);
    }
    step(&mut world);
    let sim = world.get::<HairSimulation>(hair).unwrap();
    let head = entity_matrix(&world, hero) * joint_matrix(&world, hero, "head");
    assert_eq!(
        drift(sim, head),
        0.0,
        "a teleport is a reset: every point is exactly where the groom has it",
    );
    // And the tick after it, the strands are hanging off the new place rather than the old.
    step(&mut world);
    let sim = world.get::<HairSimulation>(hair).unwrap();
    assert!(
        sim.positions()
            .iter()
            .all(|p| p.distance(head.transform_point3(Vec3::ZERO)) < 1.0),
        "the strands came with the character",
    );
}

/// How far the furthest point of a groom is from where its root transform has it.
fn drift(hair: &HairSimulation, root: Mat4) -> f32 {
    hair.positions()
        .iter()
        .zip(hair.rest())
        .map(|(point, rest)| point.distance(root.transform_point3(*rest)))
        .fold(0.0f32, f32::max)
}

#[test]
fn the_wind_takes_the_tips_downwind() {
    let dir = scratch("wind");
    let groom = write_groom(&dir, "ring", &ring(16));
    write_character(&dir, &format!("(groom: \"{groom}\", joint: \"head\")"));
    let scene =
        r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#;
    let run = |wind: Vec3| {
        let mut world = world_with(&dir, scene);
        world.insert_resource(Wind(wind));
        let hero = named(&world, "Hero");
        let hair = grooms_of(&world, hero)[0];
        for _ in 0..120 {
            step(&mut world);
        }
        let sim = world.get::<HairSimulation>(hair).unwrap();
        let tips: Vec<Vec3> = (0..sim.guide_count())
            .map(|guide| sim.positions()[guide * POINTS + POINTS - 1])
            .collect();
        tips.iter().copied().sum::<Vec3>() / tips.len() as f32
    };
    // A gale, and short strands: a groom's shape constraint pulls hard enough that a breeze
    // moves a three-centimetre segment by less than a millimetre.
    let still = run(Vec3::ZERO);
    let blown = run(Vec3::new(25.0, 0.0, 0.0));
    assert!(
        blown.x > still.x + 0.01,
        "the tips go downwind: {still} then {blown}",
    );
    assert!(
        still.x.abs() < 1e-4,
        "and still air leaves the ring where it hangs: {still}",
    );
}

/// Two runs in one process, and two more in processes with different worker counts, produce
/// the same report down to the byte -- hair hashes and all.
#[test]
fn the_cpu_path_repeats_across_runs_and_across_thread_counts() {
    let dir = scratch("determinism");
    let groom = write_groom(&dir, "ring", &ring(24));
    let brows = write_groom(&dir, "brows", &ring(6));
    write_character(
        &dir,
        &format!("(groom: \"{groom}\", joint: \"head\"), (groom: \"{brows}\", joint: \"head\")"),
    );
    let run = || {
        let mut world = world_with(
            &dir,
            r#"(environment: (hair: Cpu), entities: [
                (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
            ])"#,
        );
        world.insert_resource(Wind(Vec3::new(2.0, 0.0, -1.0)));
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
    assert_eq!(
        first.hair.len(),
        1,
        "the brows are not simulated: {:?}",
        first.hair
    );
    assert!(first.hair.values().all(|&hash| hash != 0));
    assert_eq!(first, run(), "twice in one process");
    assert!(
        first.to_json().contains("\"hair\""),
        "and the hashes are in the report: {}",
        first.to_json(),
    );

    // The same again in a process with one worker. `ackee_core::tasks` reads `ACKEE_THREADS`
    // once per process, so this re-runs the test binary rather than setting the variable here,
    // which is how the graph, physics and script determinism tests do it.
    if std::env::var_os("ACKEE_HAIR_CHILD").is_some() {
        println!("HAIR {}", first.to_json().replace('\n', " "));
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
            .env("ACKEE_HAIR_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("HAIR "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("HAIR ").trim(),
            first.to_json().replace('\n', " ").trim(),
            "with ACKEE_THREADS={threads}",
        );
    }
}

/// A character and its grooms cooked into a pack and spawned out of it, with no loose files
/// anywhere near the world, come out as the same hair.
#[test]
fn a_cooked_pack_spawns_the_hair_the_loose_files_did() {
    use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};

    let dir = scratch("pack");
    let groom = write_groom(&dir, "ring", &ring(16));
    write_character(&dir, &format!("(groom: \"{groom}\", joint: \"head\")"));
    let scene =
        r#"(entities: [(name: Some("Hero"), character: Some((asset: "hero.character.ron")))])"#;
    std::fs::write(dir.join("level.ron"), scene).unwrap();

    let loose = {
        let mut world = world_with(&dir, scene);
        let hero = named(&world, "Hero");
        for _ in 0..30 {
            step(&mut world);
        }
        let _ = hero;
        GameReport::capture(&world)
    };

    let pack = dir.join("out.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: dir.clone(),
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    assert_eq!(report.count(CookKind::Groom), 1, "the groom is in the pack");

    let mount = dir.join("mounted");
    assert!(!mount.exists(), "nothing loose under the mount point");
    vfs::mount(&mount, vfs::Pack::open(&pack).unwrap());
    let text = vfs::read_to_string(mount.join("level.ron")).unwrap();
    let file = SceneFile::parse(&text, &mount.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, &mount).unwrap();
    let hero = named(&world, "Hero");
    assert_eq!(grooms_of(&world, hero).len(), 1);
    for _ in 0..30 {
        step(&mut world);
    }
    let packed = GameReport::capture(&world);
    vfs::unmount(&mount);
    assert_eq!(packed.hair, loose.hair, "a pack is the same hair");
}

/// A groom a scene names and does not ship is a cook that fails rather than a player with no
/// hair.
#[test]
fn a_groom_a_scene_names_and_does_not_ship_stops_the_cook() {
    use ackee_engine::cook::{CookOptions, cook};

    let dir = scratch("missing");
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Wig"), hair: Some((groom: "hair/absent.ackhair")))])"#,
    )
    .unwrap();
    let error = cook(&CookOptions {
        root: dir.clone(),
        scene: Some(dir.join("level.ron")),
        ..Default::default()
    })
    .unwrap_err();
    assert!(error.contains("absent.ackhair"), "{error}");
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

/// With a renderer the grooms are uploaded, drawn and -- on a device with a compute
/// simulation -- stepped once per fixed tick by the engine rather than once per frame by the
/// renderer.
///
/// Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
/// is set.
#[test]
fn with_a_device_the_grooms_are_uploaded_and_stepped_once_a_tick() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let compute = renderer.caps().compute_shaders && renderer.caps().storage_buffers;
    let dir = scratch("device");
    let groom = write_groom(&dir, "ring", &ring(16));
    write_character(&dir, &format!("(groom: \"{groom}\", joint: \"head\")"));
    let file = SceneFile::parse(
        r#"(entities: [
            (transform: (translation: (0.0, 1.6, 2.0), look_at: Some((0.0, 1.6, 0.0))),
             camera: Some(())),
            (transform: (rotation: (-45.0, -30.0, 0.0)), directional_light: Some((shadows: false))),
            (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
        ])"#,
        &dir.join("level.ron"),
    )
    .unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    world.insert_resource(renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();

    let hero = named(&world, "Hero");
    let hair = grooms_of(&world, hero)[0];
    assert!(
        world
            .get::<ackee_engine::render::HairRenderer>(hair)
            .is_some(),
        "the groom was uploaded and the entity draws it",
    );
    const TICKS: u64 = 8;
    for _ in 0..TICKS {
        step(&mut world);
    }
    let counters = world
        .resource::<HairCounters>()
        .copied()
        .unwrap_or_default();
    assert_eq!(counters.grooms, 1);
    match compute {
        // The engine advances the renderer's simulation once a tick and steps none itself.
        true => {
            assert_eq!(counters.gpu_steps, TICKS, "one step per fixed tick");
            assert_eq!(counters.cpu_grooms, 0);
        }
        // A device with no compute pass falls back to the CPU, which is what `Auto` promises.
        false => {
            assert_eq!(counters.gpu_steps, 0);
            assert_eq!(counters.cpu_grooms, 1);
        }
    }

    ackee_scene::hierarchy::propagate_transforms(&mut world);
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    world.insert_resource(renderer);
    let stats = world.resource::<Renderer>().unwrap().hair_stats();
    assert_eq!(stats.grooms, 1, "the frame drew the groom");
    // Strands or cards: a groom a few dozen pixels across (the target here is 64 by 64) is
    // below `lod_strands` and is drawn as cards, which is the point of having them.
    assert!(stats.strands > 0 || stats.cards > 0, "{stats:?}");

    // And the groom's buffers go back with the character.
    ackee_engine::game::despawn_entity(&mut world, hero);
    assert!(
        world.get::<HairSimulation>(hair).is_none(),
        "the child went too"
    );
}
