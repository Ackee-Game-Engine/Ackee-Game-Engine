//! Navigation in a spawned scene (Phase 27): collected from the world's colliders, cooked
//! beside the scene, rebuilt when gameplay asks, and absent from scenes that do not ask.

use std::path::Path;

use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::nav::{LinkKind, NavWorld, POINT_LINK};
use ackee_engine::navigation::{NavLoadInfo, NavOrigin, bake_world, nav_file_for, serve_rebuilds};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;

/// A yard with a wall across it (with a way round at its north end), a raised deck reached by
/// a ladder link, a pond area and a kinematic crate that must not be baked.
const LEVEL: &str = r#"(
    environment: (
        navigation: Some((
            agents: [(name: "human"), (name: "big", radius: 0.9, height: 2.4), (name: "wisp", radius: 0.3, fly: true)],
            areas: [(name: "water", id: 2, cost: 4.0)],
            bounds: Some((min: (-15.0, -1.0, -15.0), max: (15.0, 8.0, 15.0))),
            tile_size: 32,
        )),
    ),
    entities: [
        (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (15.0, 0.5, 15.0))))),
        (name: Some("Wall"), transform: (translation: (0.0, 1.5, -2.0)),
         collider: Some((shape: Cuboid(half_extents: (0.25, 1.5, 13.0))))),
        (name: Some("Deck"), transform: (translation: (8.0, 2.85, 8.0)),
         collider: Some((shape: Cuboid(half_extents: (3.0, 0.15, 3.0))))),
        (name: Some("Ladder"), transform: (translation: (4.3, 0.0, 8.0)),
         nav_link: Some((end: (1.4, 3.0, 0.0), kind: Ladder, bidirectional: true))),
        (name: Some("Pond"), transform: (translation: (-8.0, 0.0, 8.0)),
         nav_area: Some((area: "water", size: (4.0, 2.0, 4.0)))),
        (name: Some("Crate"), transform: (translation: (-6.0, 0.5, -6.0)), rigid_body: Some((kind: Kinematic)),
         collider: Some((shape: Cuboid(half_extents: (2.0, 0.5, 2.0))))),
    ],
)"#;

fn scene() -> SceneFile {
    SceneFile::parse(LEVEL, Path::new("level.ron")).unwrap()
}

fn spawned() -> World {
    let mut world = World::new();
    spawn_scene(&mut world, &scene(), Path::new(".")).unwrap();
    world
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap()
}

fn length(world: &World, from: Vec3, to: Vec3) -> (f32, bool) {
    let nav = world.resource::<NavWorld>().unwrap();
    let path = nav.find_path(0, from, to).unwrap();
    let len = path
        .points
        .windows(2)
        .map(|w| (w[1].pos - w[0].pos).length())
        .sum();
    (len, path.partial)
}

#[test]
fn a_scene_with_the_section_gets_navigation_and_one_without_does_not() {
    let world = spawned();
    let nav = world
        .resource::<NavWorld>()
        .expect("the scene asked for navigation");
    assert_eq!(nav.agent_index("big"), Some(1));
    assert_eq!(nav.area_id("water"), Some(2));
    assert_eq!(
        world.resource::<NavLoadInfo>().unwrap().origin,
        NavOrigin::Baked
    );

    let mut plain = World::new();
    let without = SceneFile::parse(
        "(entities: [(collider: Some((shape: Cuboid(half_extents: (5.0, 0.5, 5.0)))))])",
        Path::new("plain.ron"),
    )
    .unwrap();
    spawn_scene(&mut plain, &without, Path::new(".")).unwrap();
    assert!(plain.resource::<NavWorld>().is_none());
}

#[test]
fn paths_go_round_the_wall_and_over_where_the_kinematic_crate_stands() {
    let world = spawned();
    let (len, partial) = length(
        &world,
        Vec3::new(-5.0, 0.0, -6.0),
        Vec3::new(5.0, 0.0, -6.0),
    );
    assert!(!partial);
    // Round the wall's north end (z = 11) and back: well over the 10 m straight line.
    assert!(len > 30.0, "{len}");
    // The crate is kinematic, so its ground is still floor.
    let nav = world.resource::<NavWorld>().unwrap();
    let h = nav.height(0, Vec3::new(-6.0, 0.2, -6.0)).unwrap();
    assert!(h.abs() < 0.1, "{h}");
}

#[test]
fn the_ladder_link_carries_its_entity() {
    let world = spawned();
    let nav = world.resource::<NavWorld>().unwrap();
    let path = nav
        .find_path(0, Vec3::new(2.0, 0.0, 8.0), Vec3::new(9.0, 3.0, 8.0))
        .unwrap();
    assert!(!path.partial, "{:?}", path.points);
    let link = path
        .points
        .iter()
        .find(|p| p.flags & POINT_LINK != 0)
        .expect("the path climbs the ladder");
    let ladder = find(&world, "Ladder");
    assert_eq!(link.link, Some((LinkKind::Ladder, ladder.to_bits())));
}

#[test]
fn a_rebuild_after_the_wall_is_despawned_opens_the_way() {
    let mut world = spawned();
    let (from, to) = (Vec3::new(-5.0, 0.0, -6.0), Vec3::new(5.0, 0.0, -6.0));
    let before = world.resource::<NavWorld>().unwrap().version;
    let wall = find(&world, "Wall");
    world.despawn(wall);
    // Nothing changes until it is asked for.
    assert!(length(&world, from, to).0 > 30.0);
    world
        .resource_mut::<NavWorld>()
        .unwrap()
        .request_rebuild(Vec3::new(-1.0, 0.0, -15.0), Vec3::new(1.0, 3.0, 11.0));
    assert!(serve_rebuilds(&mut world) > 0);
    let (len, partial) = length(&world, from, to);
    assert!(!partial);
    assert!((len - 10.0).abs() < 0.5, "{len}");
    let nav = world.resource::<NavWorld>().unwrap();
    assert!(nav.version > before);
    assert!(nav.path_stale(0, &[from, to], before));
}

/// A rebuild collects only the ground it reads, from the chunks the last collection made where
/// nothing changed: what it bakes is, byte for byte, what it bakes from the whole input made
/// afresh -- after a collider is despawned, and after one is moved.
#[test]
fn a_rebuild_from_its_own_ground_bakes_what_the_whole_input_would() {
    let rebuild = |world: &mut World, min: Vec3, max: Vec3, whole: bool| {
        world
            .resource_mut::<NavWorld>()
            .unwrap()
            .request_rebuild(min, max);
        if whole {
            let desc = scene().environment.navigation.unwrap();
            let input = ackee_engine::navigation::collect_input(world, &desc);
            world
                .resource_mut::<NavWorld>()
                .unwrap()
                .serve_requests(&input);
        } else {
            assert!(serve_rebuilds(world) > 0);
        }
        world.resource::<NavWorld>().unwrap().data.hash()
    };
    let (mut fast, mut whole) = (spawned(), spawned());
    for world in [&mut fast, &mut whole] {
        let wall = find(world, "Wall");
        world.despawn(wall);
    }
    let (min, max) = (Vec3::new(-1.0, 0.0, -15.0), Vec3::new(1.0, 3.0, 11.0));
    assert_eq!(
        rebuild(&mut fast, min, max, false),
        rebuild(&mut whole, min, max, true),
        "the wall gone"
    );
    for world in [&mut fast, &mut whole] {
        let deck = find(world, "Deck");
        world.get_mut::<Transform>(deck).unwrap().translation = Vec3::new(8.0, 2.85, 6.5);
        ackee_engine::scene::hierarchy::propagate_transforms(world);
    }
    let (min, max) = (Vec3::new(4.0, 0.0, 3.0), Vec3::new(12.0, 4.0, 12.0));
    assert_eq!(
        rebuild(&mut fast, min, max, false),
        rebuild(&mut whole, min, max, true),
        "the deck moved"
    );
}

#[test]
fn the_cooked_file_is_used_when_current_and_ignored_when_a_collider_moved() {
    let dir = std::env::temp_dir().join(format!("ackee_nav_cooked_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scene_path = dir.join("level.ron");
    std::fs::write(&scene_path, LEVEL).unwrap();
    // Bake the way the cook does: spawn, collect, write beside the scene.
    let mut world = spawned();
    let desc = scene().environment.navigation.unwrap();
    let (_, data) = bake_world(&mut world, &desc);
    std::fs::write(
        nav_file_for(&scene_path),
        ackee_engine::nav::format::write(&data),
    )
    .unwrap();

    let load = |text: &str| {
        let mut world = World::new();
        world.insert_resource(GameAssets {
            root: dir.clone(),
            scene: scene_path.clone(),
            save_dir: dir.join("saves"),
        });
        let scene = SceneFile::parse(text, &scene_path).unwrap();
        spawn_scene(&mut world, &scene, &dir).unwrap();
        world
    };
    let current = load(LEVEL);
    assert_eq!(
        current.resource::<NavLoadInfo>().unwrap().origin,
        NavOrigin::Cooked
    );
    // And it answers exactly as a fresh bake does.
    let fresh = spawned();
    let q = |w: &World| {
        w.resource::<NavWorld>().unwrap().find_path(
            0,
            Vec3::new(-5.0, 0.0, -6.0),
            Vec3::new(9.0, 3.0, 8.0),
        )
    };
    assert_eq!(q(&current), q(&fresh));

    let moved = load(&LEVEL.replace("(8.0, 2.85, 8.0)", "(8.0, 2.85, 7.5)"));
    assert_eq!(
        moved.resource::<NavLoadInfo>().unwrap().origin,
        NavOrigin::Baked
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_worlds_holding_the_scene_bake_the_same_bytes() {
    // An extra entity spawned first shifts every entity id; the input does not care.
    let mut a = World::new();
    spawn_scene(&mut a, &scene(), Path::new(".")).unwrap();
    let mut b = World::new();
    let _ = b.spawn();
    let _ = b.spawn();
    spawn_scene(&mut b, &scene(), Path::new(".")).unwrap();
    let desc = scene().environment.navigation.unwrap();
    let (_, da) = bake_world(&mut a, &desc);
    let (_, db) = bake_world(&mut b, &desc);
    assert_eq!(da.hash(), db.hash());
}

#[test]
fn the_cook_bakes_the_same_bytes_the_player_would_and_packs_them() {
    use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
    use ackee_engine::vfs;
    let dir = std::env::temp_dir().join(format!("ackee_nav_cook_{}", std::process::id()));
    let assets = dir.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("level.ron"), LEVEL).unwrap();
    // A stale file on disk is not packed as it is: the cook bakes its own.
    std::fs::write(assets.join("level.nav"), b"stale").unwrap();
    let pack = dir.join("game.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            cache: Some(dir.join("cache")),
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    assert_eq!(report.count(CookKind::Navigation), 1);
    let on_disk = std::fs::read(assets.join("level.nav")).unwrap();
    let mut world = spawned();
    let desc = scene().environment.navigation.unwrap();
    let (_, data) = bake_world(&mut world, &desc);
    assert_eq!(
        on_disk,
        ackee_engine::nav::format::write(&data),
        "the player's bake"
    );

    let mounted = dir.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    assert_eq!(
        vfs::read_packed(mounted.join("level.nav"))
            .unwrap()
            .unwrap(),
        on_disk
    );
    // A second cook takes the cached bake.
    let again = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            cache: Some(dir.join("cache")),
            ..Default::default()
        },
        &dir.join("again.ackpak"),
    )
    .unwrap();
    assert_eq!(again.count(CookKind::Navigation), 1);
    assert_eq!(std::fs::read(assets.join("level.nav")).unwrap(), on_disk);
    vfs::unmount(&mounted);
    let _ = std::fs::remove_dir_all(&dir);
}
