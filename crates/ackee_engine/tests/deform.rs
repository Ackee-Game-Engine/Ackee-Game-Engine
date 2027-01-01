//! Entities that dent (ABI 1.66, ADR 0167) in whole games: a crate that falls is dented once, its
//! weak part comes off as a body and its pane breaks, a save has it so, and the picture shows it.

mod support;

use std::path::Path;

use ackee_engine::asset::ImageData;
use ackee_engine::game::{GameAssets, GamePlugin, InputReplay, capture_scene};
use ackee_engine::physics::{Physics, RigidBody};
use ackee_engine::platform::InputRecording;
use ackee_engine::render::{RenderError, Visibility};
use ackee_engine::scene::hierarchy::parent;
use ackee_engine::{App, EngineError};
use ackee_script_host::{Deformable, DeformableData};
use support::named;

/// A ball of a fine mesh over a floor, with a lid and a pane, and a camera and a light on it.
fn scene(height: f32, more: &str) -> String {
    format!(
        r#"(entities: [
            (name: Some("Camera"), transform: (translation: (0.0, 0.8, 5.0)), camera: Some(())),
            (name: Some("Sun"), transform: (rotation: (-45.0, 30.0, 0.0)),
             directional_light: Some((intensity: 3.0))),
            (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
             collider: Some((shape: Cuboid(half_extents: (50.0, 0.5, 50.0))))),
            (name: Some("Shell"), transform: (translation: (0.0, {height:?}, 0.0), scale: (2.0, 2.0, 2.0)),
             mesh: Some(Sphere), rigid_body: Some((mass: Some(100.0))),
             collider: Some((shape: Ball(radius: 0.5), restitution: 0.0)),
             deformable: Some((radius: 1.2, deepest: 0.6, give: 0.1, parts: [
                (name: "Lid", holds: 2.0, mass: 5.0),
                (name: "Pane", holds: 1.0, glass: true),
                (name: "Bolt", holds: 0.0),
             ], {more})),
             children: [
                (name: Some("Lid"), transform: (translation: (0.3, -0.3, 0.0), scale: (0.2, 0.2, 0.2)), mesh: Some(Cube)),
                (name: Some("Pane"), transform: (translation: (0.0, -0.3, 0.3), scale: (0.2, 0.2, 0.2)), mesh: Some(Cube)),
                (name: Some("Bolt"), transform: (translation: (0.0, 0.4, 0.0), scale: (0.1, 0.1, 0.1)), mesh: Some(Cube)),
             ]),
        ])"#
    )
}

fn app(dir: &Path, scene: &str) -> App {
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    app
}

#[test]
fn a_fall_dents_it_and_takes_off_what_does_not_hold() {
    let dir = support::scratch("deform", "fall");
    let mut game = app(&dir, &scene(5.0, "")).into_simulation().unwrap();
    let shell = named(game.world(), "Shell");
    let (lid, pane, bolt) = (
        named(game.world(), "Lid"),
        named(game.world(), "Pane"),
        named(game.world(), "Bolt"),
    );
    let mut dents = Vec::new();
    for _ in 0..240 {
        game.step().unwrap();
        let data = game.world().get::<DeformableData>(shell).unwrap();
        if dents.last() != Some(&data.dents) {
            dents.push(data.dents);
        }
    }
    let world = game.world();
    assert_eq!(dents, [0, 1], "it lies there after and is dented no more");
    let data = *world.get::<DeformableData>(shell).unwrap();
    // It came down at 9 metres a second, and gives a tenth of a metre for each past 1.5.
    assert!(data.damage > 0.9, "{data:?}");
    assert_eq!(data.parts_off, 2);
    assert!(!world.get::<Visibility>(pane).unwrap().visible);
    assert_eq!(parent(world, lid), None);
    assert!(world.get::<RigidBody>(lid).is_some());
    assert_eq!(parent(world, bolt), Some(shell));
    let physics = world.resource::<Physics>().unwrap();
    assert!((physics.mass(lid).unwrap() - 5.0).abs() < 0.01);

    let saved = capture_scene(world);
    let mut back = app(&dir, &saved.to_ron()).into_simulation().unwrap();
    for _ in 0..3 {
        back.step().unwrap();
    }
    let world = back.world();
    let again = *world.get::<DeformableData>(named(world, "Shell")).unwrap();
    assert_eq!((again.dents, again.damage), (data.dents, data.damage));
    assert!(
        !world
            .get::<Visibility>(named(world, "Pane"))
            .unwrap()
            .visible
    );
    let lid = named(world, "Lid");
    assert!(parent(world, lid).is_none() && world.get::<RigidBody>(lid).is_some());
    assert_eq!(world.query_ref::<&Deformable>().count(), 1);
}

fn picture(dir: &Path, scene: &str) -> Option<ImageData> {
    match app(dir, scene).run_headless(160, 120, 4) {
        Ok(image) => Some(image),
        Err(EngineError::Render(RenderError::NoAdapter(error)))
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

/// How many pixels are lit: the floor has no mesh.
fn differing(a: &ImageData, b: &ImageData) -> usize {
    (a.rgba8.as_chunks::<4>().0.iter())
        .zip(b.rgba8.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 12))
        .count()
}

#[test]
fn the_picture_shows_the_dent() {
    let dir = support::scratch("deform", "picture");
    let Some(whole) = picture(&dir, &scene(1.0, "")) else {
        return;
    };
    let same = picture(&dir, &scene(1.0, "dents: []")).unwrap();
    assert_eq!(whole.rgba8, same.rgba8);
    let dented = "dents: [(at: (0.9, 0.3, 0.3), push: (-0.6, 0.0, 0.0), radius: 1.2)]";
    let dented = picture(&dir, &scene(1.0, dented)).unwrap();
    let moved = differing(&whole, &dented);
    assert!(moved > 150, "{moved}");
}
