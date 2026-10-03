//! ABI 1.22 from gameplay code (`Concierge` in the Rust probe, `CppConcierge` in the C++ one):
//! positional sounds, fonts and wrapped text, the clip, typed text and key labels, debug lines
//! and the SDKs' easing.

use std::path::PathBuf;

use ackee_audio::Audio;
use ackee_ecs::World;
use ackee_platform::{Input, KeyCode, KeyboardLayout, TextCapture};
use ackee_reflect::PropertyValue;
use ackee_render::text::UiFonts;
use ackee_scene::ui::{TextAlign, UiCanvas, UiCommand};
use ackee_scene::{AudioRequest, DebugLineRequest, DebugLines, EngineRequests, Transform};
use ackee_script_host::ScriptHost;

/// Everything a run of the probe's 1.22 calls left in the world, to compare across languages.
#[derive(Debug, Clone, PartialEq)]
pub struct FrontOfHouse {
    pub audio: Vec<AudioRequest>,
    pub canvas: Vec<UiCommand>,
    pub lines: Vec<DebugLineRequest>,
    pub properties: Vec<(String, PropertyValue)>,
    pub capture: bool,
}

/// The fonts directory the probes' `ui_font` reads from: the renderer's test fonts.
fn fonts_root() -> PathBuf {
    super::workspace_root().join("crates/ackee_render/tests/fonts")
}

/// Runs the probe's 1.22 functions in a fresh world and checks what they did; returns it all
/// for the caller to compare with the other language's run.
pub fn check_front_of_house(
    host: &mut ScriptHost,
    world: &mut World,
    type_name: &str,
) -> FrontOfHouse {
    world.insert_resource(Audio::silent());
    world.insert_resource(EngineRequests::default());
    world.insert_resource(UiCanvas::default());
    world.insert_resource(UiFonts::new(fonts_root()));
    world.insert_resource(DebugLines::default());
    let mut input = Input::default();
    input.add_text("h\u{e9}llo\u{8}");
    world.insert_resource(input);
    let mut layout = KeyboardLayout::default();
    layout.set(KeyCode::KeyW, "Z");
    world.insert_resource(layout);

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    for function in ["sounds", "text", "typing", "draw", "easing"] {
        host.call_function(world, entity, type_name, function, &[])
            .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"));
    }
    let property = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let names = [
        "has",
        "shot",
        "hum",
        "attached",
        "font",
        "measured_width",
        "measured_height",
        "typed",
        "label",
        "ease_fingerprint",
        "eased",
    ];
    let properties: Vec<(String, PropertyValue)> = names
        .iter()
        .map(|name| ((*name).to_owned(), property(name)))
        .collect();
    let get = |name: &str| {
        properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };

    // The positional sounds: handles from the audio's own counter, a one-shot and a loop on
    // the ambience bus, attached to the probe's entity.
    assert_eq!(get("has"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("shot"), PropertyValue::U32(1), "{type_name}");
    assert_eq!(get("hum"), PropertyValue::U32(2), "{type_name}");
    assert_eq!(get("attached"), PropertyValue::Bool(true), "{type_name}");
    let audio = world.resource::<EngineRequests>().unwrap().audio.clone();
    assert_eq!(
        audio,
        [
            AudioRequest::PlayAt {
                handle: 1,
                bus: 2,
                path: "sounds/shot.wav".into(),
                position: [4.0, 0.0, -2.0],
                volume: 0.8,
                min_distance: 1.0,
                max_distance: 50.0,
                rolloff: 0,
                looping: false,
            },
            AudioRequest::PlayAt {
                handle: 2,
                bus: 1,
                path: "sounds/hum.ogg".into(),
                position: [0.0, 0.0, 0.0],
                volume: 0.5,
                min_distance: 2.0,
                max_distance: 12.0,
                rolloff: 1,
                looping: true,
            },
            AudioRequest::Attach { handle: 2, entity },
        ],
        "{type_name}"
    );

    // The font is the first loaded after Hack; the text is wrapped at 120 units, so it measures
    // no wider and more than a line tall, and draws between a clip and its end.
    assert_eq!(get("font"), PropertyValue::U32(1), "{type_name}");
    let (PropertyValue::F32(width), PropertyValue::F32(height)) =
        (get("measured_width"), get("measured_height"))
    else {
        panic!("{type_name}: measurements are numbers");
    };
    assert!(width > 0.0 && width <= 120.0, "{type_name}: {width}");
    assert!(
        height >= 40.0 && height % 20.0 == 0.0,
        "{type_name}: {height}"
    );
    let fonts = world.resource::<UiFonts>().unwrap();
    assert_eq!(
        ackee_render::text::measure(fonts, 1, 20.0, "你好 world, the quick brown fox", 120.0),
        [width, height],
        "{type_name}: the module measured what the engine measures"
    );
    let canvas = world.resource::<UiCanvas>().unwrap().commands.clone();
    assert_eq!(
        canvas,
        [
            UiCommand::Clip(Some([10.0, 10.0, 200.0, 100.0])),
            UiCommand::TextBox {
                position: [12.0, 12.0],
                size: 20.0,
                color: [1.0; 4],
                align: TextAlign::Left,
                font: 1,
                max_width: 120.0,
                text: "你好 world, the quick brown fox".into(),
            },
            UiCommand::Clip(None),
        ],
        "{type_name}"
    );

    // Typed text without its control characters, the layout's label, and the IME on.
    assert_eq!(
        get("typed"),
        PropertyValue::String("h\u{e9}llo".into()),
        "{type_name}"
    );
    assert_eq!(
        get("label"),
        PropertyValue::String("Z".into()),
        "{type_name}"
    );
    let capture = world.resource::<TextCapture>().is_some_and(|c| c.wanted);
    assert!(capture, "{type_name}");

    // A line, a box, a sphere, a capsule and an arrow.
    let lines = world.resource::<DebugLines>().unwrap().lines.clone();
    assert_eq!(lines.len(), 1 + 12 + 72 + 100 + 5, "{type_name}");
    assert_eq!(
        lines[0],
        DebugLineRequest {
            from: [0.0; 3],
            to: [1.0, 2.0, 3.0],
            color: [1.0, 0.0, 0.0, 1.0],
            on_top: true,
        },
        "{type_name}"
    );

    // The SDK's easing is the engine's, to the bit.
    assert_eq!(
        get("ease_fingerprint"),
        PropertyValue::U32(ackee_core::ease::EASE_FINGERPRINT),
        "{type_name}"
    );
    let eased = 2.0f32 + (7.0 - 2.0) * ackee_core::ease::Ease::BounceOut.apply(0.3);
    assert_eq!(get("eased"), PropertyValue::F32(eased), "{type_name}");

    FrontOfHouse {
        audio,
        canvas,
        lines,
        properties,
        capture,
    }
}
