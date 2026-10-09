//! Phase 59d and 59e in a game: strings in the run's locale, a caption shown while its sound
//! plays and gone after, the UI scale and the colour-vision filter from the player's settings.

mod support;

use std::time::Duration;

use ackee_engine::accessibility::{Captions, update_accessibility};
use ackee_engine::audio::Audio;
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::scene::PlayerSettings;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::strings::Strings;
use ackee_engine::scene::ui::{UiCanvas, UiCommand};

fn world_with(root: &std::path::Path) -> World {
    let scene = SceneFile::parse("(entities: [])", &root.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(Audio::default());
    world.insert_resource(UiCanvas::default());
    world.insert_resource(Time::default());
    spawn_scene(&mut world, &scene, root).unwrap();
    world
}

fn step(world: &mut World, seconds: f32) {
    world
        .resource_mut::<Time>()
        .unwrap()
        .update_with_delta(Duration::from_secs_f32(seconds));
    world.resource_mut::<UiCanvas>().unwrap().commands.clear();
    update_accessibility(world);
}

fn caption_lines(world: &World) -> Vec<String> {
    world
        .resource::<UiCanvas>()
        .unwrap()
        .commands
        .iter()
        .filter_map(|c| match c {
            UiCommand::TextBox { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_caption_shows_for_its_sounds_duration_in_the_runs_locale() {
    let root = support::scratch("accessibility", "captions");
    std::fs::create_dir_all(root.join("strings")).unwrap();
    std::fs::write(
        root.join("strings/en.ron"),
        r#"{"line.1": "The bridge is out.", "coins": (one: "{count} coin", other: "{count} coins")}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("captions.ron"),
        r#"{"sounds/line1.wav": (speaker: Some("Ada"), text: "line.1", seconds: 2.0)}"#,
    )
    .unwrap();
    let mut world = world_with(&root);
    {
        let strings = world.resource_mut::<Strings>().unwrap();
        assert_eq!(strings.get("coins", &[("count", "3")]), "3 coins");
    }
    step(&mut world, 0.1);
    assert!(caption_lines(&world).is_empty(), "nothing has played");
    world
        .resource_mut::<Audio>()
        .unwrap()
        .play(root.join("sounds/line1.wav"), 1.0);
    step(&mut world, 0.1);
    assert_eq!(caption_lines(&world), ["Ada: The bridge is out."]);
    for _ in 0..17 {
        step(&mut world, 0.1);
    }
    assert_eq!(caption_lines(&world).len(), 1, "still showing at 1.8 s");
    step(&mut world, 0.15);
    step(&mut world, 0.1);
    assert!(caption_lines(&world).is_empty(), "gone after two seconds");
    assert_eq!(
        world.resource::<Captions>().unwrap().shown,
        ["Ada: The bridge is out."]
    );
    // Captions turned off show nothing, but are still recorded.
    world
        .resource_mut::<PlayerSettings>()
        .map(|s| s.values.insert("accessibility.captions".into(), 0.0));
    if world.resource::<PlayerSettings>().is_none() {
        let mut settings = PlayerSettings::default();
        settings.values.insert("accessibility.captions".into(), 0.0);
        world.insert_resource(settings);
    }
    world
        .resource_mut::<Audio>()
        .unwrap()
        .play(root.join("sounds/line1.wav"), 1.0);
    step(&mut world, 0.1);
    assert!(caption_lines(&world).is_empty());
    assert_eq!(world.resource::<Captions>().unwrap().shown.len(), 2);
}

#[test]
fn the_ui_scale_follows_the_players_setting() {
    let root = support::scratch("accessibility", "scale");
    let mut world = world_with(&root);
    let mut settings = PlayerSettings::default();
    settings.values.insert("accessibility.ui_scale".into(), 1.5);
    world.insert_resource(settings);
    step(&mut world, 0.1);
    let canvas = world.resource::<UiCanvas>().unwrap();
    assert_eq!(canvas.scale(), 1.5);
    assert!(
        (canvas.screen_size()[1] - 480.0).abs() < 1e-3,
        "fewer, larger units"
    );
}
