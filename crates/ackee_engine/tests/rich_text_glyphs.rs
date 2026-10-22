//! Phase 59b in a game: a rich-text prompt's `[icon=Jump]` follows the device the player last
//! touched, through the engine's own path -- the input replay moves `Input::last_device`, and
//! `resolve_ui_icons` turns the icon into that device's button as the frame's UI is prepared.
//! The keyboard first, then a pad, then the keyboard again.

mod support;

use std::sync::{Arc, Mutex};

use ackee_engine::game::{GameAssets, GamePlugin, InputReplay, labels};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::ui::{TextAlign, UiCanvas, UiCommand};
use ackee_engine::schedule::{Stage, system};

/// The replay: Space at frame 3, a pad's south button at frame 20, Space again at frame 40.
const REPLAY: &str = r#"(
    version: 2,
    events: [
        (frame: 3, key: Space, down: true),
        (frame: 5, key: Space, down: false),
        (frame: 40, key: Space, down: true),
        (frame: 42, key: Space, down: false),
    ],
    pads: [
        (frame: 18, pad: 0, input: Connected(family: Xbox, rumble: true)),
        (frame: 20, pad: 0, input: Button(button: South, down: true)),
        (frame: 22, pad: 0, input: Button(button: South, down: false)),
    ],
)"#;

#[test]
fn a_prompts_glyph_follows_the_device_in_a_replay() {
    let dir = support::scratch("rich_text_glyphs", "replay");
    std::fs::write(dir.join("level.ron"), "(entities: [])").unwrap();
    std::fs::write(
        dir.join("input.ron"),
        r#"(actions: {"Jump": [Key(Space), PadButton(South)]})"#,
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: Some(dir.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    // Gameplay's prompt, drawn every frame before the frame's UI is prepared.
    app.add_system_to(
        Stage::Update,
        system(|world: &mut World| {
            if let Some(canvas) = world.resource_mut::<UiCanvas>() {
                canvas.rich_text(
                    [40.0, 40.0],
                    32.0,
                    [1.0; 4],
                    TextAlign::Left,
                    0,
                    0,
                    "Press [icon=Jump] to jump",
                );
            }
        })
        .before(labels::UI_IMAGES),
    );
    // What the prompt became, each frame, after the icons were resolved and before the frame's
    // UI is cleared.
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let record = Arc::clone(&seen);
    app.add_system_to(
        Stage::PostUpdate,
        system(move |world: &mut World| {
            let text = world.resource::<UiCanvas>().and_then(|canvas| {
                canvas.commands.iter().find_map(|command| match command {
                    UiCommand::RichText { text, .. } => Some(text.clone()),
                    _ => None,
                })
            });
            record.lock().unwrap().push(text.unwrap_or_default());
        }),
    );
    let replay = ron::from_str::<InputRecording>(REPLAY).unwrap();
    app.world_mut().insert_resource(InputReplay(replay));
    let mut game = app.into_simulation().unwrap();
    for _ in 0..50 {
        game.step().unwrap();
    }
    let seen = seen.lock().unwrap().clone();
    assert!(seen.len() >= 50, "{} frames recorded", seen.len());
    let device = |frame: usize| {
        let text = &seen[frame];
        assert!(
            !text.contains("[icon="),
            "frame {frame}: unresolved: {text}"
        );
        if text.contains("ui/glyphs/PadSouth.png") {
            "pad"
        } else if text.contains("ui/glyphs/Space.png") {
            "keyboard"
        } else {
            panic!("frame {frame}: {text}")
        }
    };
    assert_eq!(device(10), "keyboard", "after Space");
    assert_eq!(device(30), "pad", "after the pad's south button");
    assert_eq!(device(48), "keyboard", "after Space again");
}
