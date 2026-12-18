//! The ABI 1.40 check both probes run (Phase 59): every UI and accessibility call from gameplay
//! code against a world with French strings, a world canvas on the probe's entity and a
//! `floor` without one.

use std::collections::BTreeMap;

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::strings::{PluralForms, StringEntry, StringTable, Strings};
use ackee_scene::ui::{UiCanvas, UiCommand, WorldCanvas};
use ackee_scene::{Name, Transform};
use ackee_script_host::{CaptionRequests, ScriptHost};

fn table(entries: &[(&str, StringEntry)]) -> StringTable {
    StringTable {
        entries: entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    }
}

/// `type_name`'s `play` makes every 1.40 call; both probes must report the same.
pub fn check_ui(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let mut tables = BTreeMap::new();
    tables.insert(
        "fr".to_owned(),
        table(&[
            (
                "hud.coins",
                StringEntry::Plural(PluralForms {
                    one: Some("{count} pièce".into()),
                    other: "{count} pièces".into(),
                    ..Default::default()
                }),
            ),
            ("hud.greet", StringEntry::Text("Salut {name}".into())),
        ]),
    );
    tables.insert(
        "en".to_owned(),
        table(&[("hud.greet", StringEntry::Text("Hello {name}".into()))]),
    );
    world.insert_resource(Strings {
        tables,
        locale: "fr".into(),
        default_locale: "en".into(),
        ..Default::default()
    });
    world.spawn_bundle((Transform::default(), Name("floor".into())));
    let entity = world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 0.0),
        WorldCanvas {
            size: [2.0, 0.5],
            units: [400.0, 100.0],
            billboard: false,
            depth_test: false,
            commands: Vec::new(),
        },
    ));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let text = |value: &str| PropertyValue::String(value.into());
    assert_eq!(get("coins"), text("1 pièce"), "{type_name}: French's one");
    assert_eq!(get("greeting"), text("Salut Ada"), "{type_name}");
    assert_eq!(get("missing"), text("no.such.key"), "{type_name}");
    assert_eq!(get("locale"), text("fr"), "{type_name}");
    assert_eq!(get("captioned"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("on_canvas"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(
        get("on_nothing"),
        PropertyValue::Bool(false),
        "{type_name}: the floor has no canvas"
    );
    assert_eq!(
        get("hit"),
        PropertyValue::Bool(false),
        "{type_name}: no mouse, no camera"
    );
    let kinds: Vec<&str> = world
        .resource::<UiCanvas>()
        .unwrap()
        .commands
        .iter()
        .map(|command| match command {
            UiCommand::RoundedRect { .. } => "rounded",
            UiCommand::Border { .. } => "border",
            UiCommand::LinearGradient { .. } => "linear",
            UiCommand::RadialGradient { .. } => "radial",
            UiCommand::NineSlice { .. } => "nine",
            UiCommand::Quad { .. } => "quad",
            UiCommand::Triangles { .. } => "triangles",
            UiCommand::RichText { .. } => "rich",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "rounded", "border", "linear", "radial", "nine", "quad", "rich"
        ],
        "{type_name}: the screen's draws"
    );
    let canvas = world.get::<WorldCanvas>(entity).unwrap();
    assert!(
        matches!(canvas.commands[..], [UiCommand::RoundedRect { radius, .. }] if radius == 4.0),
        "{type_name}: the world canvas's draw: {:?}",
        canvas.commands
    );
    assert_eq!(
        world.resource::<CaptionRequests>().unwrap().0,
        [(Some("ada".to_owned()), "line.hello".to_owned(), 2.0)]
    );
}

/// What the widget kit's scripted run logs (Phase 59f): frame by frame, what each widget did,
/// where the focus is, the list's top row, and whether a click or a hover sounded.
pub const WIDGETS_LOG: &str = concat!(
    "0: focus=0 first=0;",
    "1: focus=1 first=0 h;",
    "2: sub=1 focus=1 first=0 c;",
    "3: diff=1 focus=2 first=0 c h;",
    "4: vol=550 focus=3 first=0 h;",
    "5: vol=500 focus=3 first=0 c;",
    "6: focus=4 first=0 h;",
    "7: focus=5 first=0 h;",
    "8: focus=6 first=1 h;",
    "9: pick=2 focus=6 first=1 c;",
    "10: focus=4 first=0 h;",
    "11: tab=1 focus=4 first=0 c;",
    "12: name=Ada focus=9 first=0 h;",
    "13: name=Ad focus=9 first=0;",
    "14: rebind focus=10 first=0 c h;",
    "15: back focus=10 first=0;",
    "16: focus=0 first=0 h;",
    "17: focus=10 first=0 h;",
);

/// FNV-1a of the run's draws, as `Debug` prints them: the same rectangles and text from both
/// languages.
pub const WIDGETS_DRAWS: u64 = 0x230e_0645_f11d_b256;
/// How many widgets the scripted run describes to a screen reader, and the hash of them.
const WIDGETS_ACCESSIBLE: (usize, u64) = (252, 0x3318_8c8a_a4cb_ec1f);

/// Runs `type_name`'s scripted widget run and checks its log and its draws.
pub fn check_widgets(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let log = match host.get_property(world, entity, type_name, "log") {
        Some(PropertyValue::String(log)) => log,
        other => panic!("{type_name}.log: {other:?}"),
    };
    let commands = &world.resource::<UiCanvas>().unwrap().commands;
    let draws = format!("{commands:?}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let lines: Vec<&str> = log.split(';').collect();
    assert_eq!(
        log,
        WIDGETS_LOG,
        "{type_name}: the log, frame by frame:\n{}",
        lines.join("\n")
    );
    assert_eq!(
        draws,
        WIDGETS_DRAWS,
        "{type_name}: {} draws hash to {draws:#x}",
        commands.len()
    );
    // What the kit told a screen reader (ABI 1.49): each widget's role, label and focus.
    let accessible = &world.resource::<UiCanvas>().unwrap().accessible;
    let described = format!("{accessible:?}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(
        (accessible.len(), described),
        WIDGETS_ACCESSIBLE,
        "{type_name}: {} widgets described, hashing to {described:#x}; the first: {:?}",
        accessible.len(),
        accessible.first()
    );
}

/// What the text field's scripted session logs (Phase 70d), frame by frame: the text, the
/// caret and the selection's other end in bytes, the clipboard, whether it copied and whether
/// the text changed, and the IME window's left edge in hundredths of a UI unit.
pub const TYPING_LOG: &str = concat!(
    "0:hello world|11|11||0|1|36058;",
    "1:hello world|6|11||0|0|30941;",
    "2:hello world|6|11|world|1|0|30941;",
    "3:hello there|11|11|world|0|1|36058;",
    "4:hello there|0|0|world|0|0|24800;",
    "5:worldhello there|5|5|world|0|1|29917;",
    "6:hello there|0|0|world|0|1|24800;",
    "7:hello world|6|11|world|0|1|30941;",
    "8:hello there|0|0|world|0|1|24800;",
    "9:|0|0|hello there|1|1|24800;",
    "10:hello there|11|11|hello there|0|1|36058;",
    "11:hello there|11|11|hello there|0|0|38105;",
    "12:hello there|11|11|hello there|0|0|37082;",
    "13:hello there\u{65E5}\u{672C}|17|17|hello there|0|1|38105;",
    "14:hello there\u{65E5}\u{672C}|14|14|hello there|0|0|37082;",
    "15:hello there\u{65E5}|14|14|hello there|0|1|37082;",
    "16:hello there|11|11|hello there|0|1|36058;",
    "17:hello there|11|11|hello there|0|0|36058;",
);

/// FNV-1a of the session's draws: the same selection, composition and caret from both languages.
pub const TYPING_DRAWS: u64 = 0x660b_9383_374f_2050;

/// Runs `type_name`'s scripted typing session and checks its log and its draws.
pub fn check_typing(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let log = match host.get_property(world, entity, type_name, "log") {
        Some(PropertyValue::String(log)) => log,
        other => panic!("{type_name}.log: {other:?}"),
    };
    let commands = &world.resource::<UiCanvas>().unwrap().commands;
    let draws = format!("{commands:?}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let lines: Vec<&str> = log.split(';').collect();
    assert_eq!(
        log,
        TYPING_LOG,
        "{type_name}: the log, frame by frame:\n{}",
        lines.join("\n")
    );
    assert_eq!(
        draws,
        TYPING_DRAWS,
        "{type_name}: {} draws hash to {draws:#x}",
        commands.len()
    );
}

/// Phase 59c on the GPU: the world [`check_ui`] left -- its screen draws and the world canvas
/// on the probe's entity, tested against the scene's depth -- drawn from a camera in front of
/// the canvas, with a block between them hiding the canvas's right half. `None` without a GPU
/// adapter, unless `ACKEE_REQUIRE_GPU=1` is set. The second image is the same with the canvas
/// drawn over the scene, as an untested one is.
pub fn draw_ui(world: &mut World) -> Option<(ackee_asset::ImageData, ackee_asset::ImageData)> {
    use ackee_core::math::Vec3;
    use ackee_render::{
        Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer,
    };
    let mut renderer = match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping the GPU half: no adapter available ({e})");
            return None;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let block = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 3.0).looking_at(Vec3::new(0.0, 2.0, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.5, -1.0), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        // In front of the right half of the canvas's rounded rectangle, which sits left of
        // the canvas's middle.
        Transform::from_xyz(-0.1, 2.0, 1.0).with_scale(Vec3::new(0.7, 1.0, 0.2)),
        MeshRenderer {
            mesh: block,
            material: grey,
        },
    ));
    fn set_depth_test(world: &mut World, on: bool) {
        for (_, canvas) in world.query::<(ackee_ecs::Entity, &mut WorldCanvas)>() {
            canvas.depth_test = on;
        }
    }
    set_depth_test(world, true);
    renderer.render_world(world).unwrap();
    let tested = renderer.read_pixels().unwrap();
    set_depth_test(world, false);
    renderer.render_world(world).unwrap();
    let over = renderer.read_pixels().unwrap();
    Some((tested, over))
}
