//! UI layouts (Phase 82): what both probes' `Layouts` must do. Their rectangles are compared to
//! the engine's (`ackee_scene::ui_layout`, the editor's and the MCP tools' copy) to the bit over
//! seven resolutions, five UI scales and two moments of the layout's animations; their scripted
//! runs of a layout's widgets and of a stack of screens must log and draw the same.

use std::path::{Path, PathBuf};

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_scene::ui::UiCanvas;
use ackee_scene::ui_layout::{Animator, Frame, Placed, UiLayout, lay_out};
use ackee_script_host::ScriptHost;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

/// The layouts every resolution and scale is tried on: the tests' own, and Ackee Blaster's HUD.
pub fn layout_files() -> Vec<PathBuf> {
    let dir = root().join("tests/layouts");
    let mut files: Vec<PathBuf> = ["parity", "menu", "options", "confirm"]
        .iter()
        .map(|name| dir.join(format!("{name}.ui.ron")))
        .collect();
    files.push(root().join("../../samples/blaster_assets/ui/hud.ui.ron"));
    files
}

/// Window sizes: 16:9 at three sizes, 21:9, 4:3, a portrait phone and an odd laptop.
pub const RESOLUTIONS: [(u32, u32); 7] = [
    (1280, 720),
    (1920, 1080),
    (3840, 2160),
    (2560, 1080),
    (1024, 768),
    (800, 1280),
    (1366, 768),
];

/// Phase 59e's UI scales, from its smallest to its largest.
pub const SCALES: [f32; 5] = [0.5, 0.75, 1.0, 1.25, 2.0];

/// The rectangles as the probes describe them (`describe_placed`).
pub fn describe(placed: &[Placed]) -> String {
    let mut out = String::new();
    for p in placed {
        out += &format!(
            "{}.{}:{:08x},{:08x},{:08x},{:08x}",
            p.node,
            p.copy,
            p.rect[0].to_bits(),
            p.rect[1].to_bits(),
            p.rect[2].to_bits(),
            p.rect[3].to_bits()
        );
        if let Some(c) = p.clip {
            out += &format!(
                "/{:08x},{:08x},{:08x},{:08x}",
                c[0].to_bits(),
                c[1].to_bits(),
                c[2].to_bits(),
                c[3].to_bits()
            );
        }
        out += &format!("@{:08x};", p.opacity.to_bits());
    }
    out
}

/// What the probes' `lay_out` does, with the engine's copy: the `open` state, every animation
/// in name order, `seconds` in sixtieths, and a safe area 3% and 4% in.
pub fn engine_lay_out(layout: &UiLayout, screen: [f32; 2], seconds: f32) -> Vec<Placed> {
    let mut animator = Animator::default();
    if layout.states.contains_key("open") {
        animator.go_to(layout, "open");
    }
    for name in layout.animations.keys() {
        animator.play(layout, name);
    }
    let steps = (seconds * 60.0).round() as i32;
    for _ in 0..steps {
        animator.update(1.0 / 60.0);
    }
    let [width, height] = screen;
    let frame = Frame {
        screen,
        safe: [width * 0.03, height * 0.04, width * 0.03, height * 0.04],
    };
    lay_out(layout, &frame, &layout.preview, &animator.overrides())
}

/// Every layout at every resolution, scale and moment: `type_name`'s rectangles are the
/// engine's, bit for bit.
pub fn check_layouts(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    let mut compared = 0;
    for path in layout_files() {
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let layout = UiLayout::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(
            layout.problems().is_empty(),
            "{}: {:?}",
            path.display(),
            layout.problems()
        );
        for (width, height) in RESOLUTIONS {
            for scale in SCALES {
                for seconds in [0.0, 0.5] {
                    let frame = Frame::for_window(width, height, scale);
                    let expected = describe(&engine_lay_out(&layout, frame.screen, seconds));
                    assert!(!expected.is_empty());
                    host.call_function(
                        world,
                        entity,
                        type_name,
                        "lay_out",
                        &[
                            PropertyValue::String(text.clone()),
                            PropertyValue::F32(frame.screen[0]),
                            PropertyValue::F32(frame.screen[1]),
                            PropertyValue::F32(seconds),
                        ],
                    )
                    .unwrap_or_else(|error| panic!("{type_name}.lay_out: {error}"));
                    let got = match host.get_property(world, entity, type_name, "rects") {
                        Some(PropertyValue::String(rects)) => rects,
                        other => panic!("{type_name}.rects: {other:?}"),
                    };
                    if got != expected {
                        let first = got
                            .split(';')
                            .zip(expected.split(';'))
                            .position(|(a, b)| a != b);
                        panic!(
                            "{type_name}: {} at {width}x{height}, scale {scale}, {seconds} s: the \
                             rectangles differ from the engine's at {first:?}:\n  {got}\nagainst\n  {expected}",
                            path.display()
                        );
                    }
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 5 * 7 * 5 * 2);
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn layout_text(name: &str) -> String {
    std::fs::read_to_string(root().join("tests/layouts").join(format!("{name}.ui.ron"))).unwrap()
}

/// What the scripted run of `parity.ui.ron`'s widgets logs, frame by frame.
pub const LAYOUT_DRAW_LOG: &str = concat!(
    "0:|focus=0|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "1:|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "2:subtitles|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=false,tab=0,volume=0.5;",
    "3:subtitles|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "4:play|focus=0|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "5:|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "6:subtitles|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=false,tab=0,volume=0.5;",
    "7:subtitles|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=10,subtitles=true,tab=0,volume=0.5;",
    "8:|focus=1|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=,pick=0,score=1234,scroll=50,subtitles=true,tab=0,volume=0.5;",
    "9:name|focus=4|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=Ada,pick=0,score=1234,scroll=50,subtitles=true,tab=0,volume=0.5;",
    "10:name|focus=4|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=Ad,pick=0,score=1234,scroll=50,subtitles=true,tab=0,volume=0.5;",
    "11:|focus=4|alive=true,debug=false,difficulty=1,fade=0.75,hp=0.46,lives=3,name=Ad,pick=0,score=1234,scroll=50,subtitles=true,tab=0,volume=0.5|back;",
);
/// FNV-1a of its draws, as `Debug` prints them.
pub const LAYOUT_DRAWS: u64 = 0x0827_1b91_df9d_8b14;

/// The scripted widget run: the log and the draws both probes make.
pub fn check_layout_draws(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "draw",
        &[PropertyValue::String(layout_text("parity"))],
    )
    .unwrap_or_else(|error| panic!("{type_name}.draw: {error}"));
    let log = match host.get_property(world, entity, type_name, "log") {
        Some(PropertyValue::String(log)) => log,
        other => panic!("{type_name}.log: {other:?}"),
    };
    let commands = &world.resource::<UiCanvas>().unwrap().commands;
    let draws = hash(&format!("{commands:?}"));
    assert_eq!(
        log,
        LAYOUT_DRAW_LOG,
        "{type_name}: the log:\n{}",
        log.replace(';', "\n")
    );
    assert_eq!(
        draws,
        LAYOUT_DRAWS,
        "{type_name}: {} draws hash to {draws:#x}",
        commands.len()
    );
}

/// What the scripted stack of screens logs, frame by frame.
pub const SCREENS_LOG: &str = concat!(
    "0:menu||-;",
    "1:menu|options|-;",
    "2:menu>options||-;",
    "3:menu>options||-;",
    "4:menu||options;",
    "5:menu|quit|-;",
    "6:menu>confirm|no|-;",
    "7:menu|quit|-;",
    "8:menu>confirm||-;",
    "9:menu>confirm||-;",
    "10:menu>confirm|yes|-|quit;",
    "11:menu||-;",
);
/// FNV-1a of its draws.
pub const SCREENS_DRAWS: u64 = 0x627b_a145_991d_457d;

/// The scripted stack of screens: the log and the draws both probes make.
pub fn check_screens(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "screens",
        &[
            PropertyValue::String(layout_text("menu")),
            PropertyValue::String(layout_text("options")),
            PropertyValue::String(layout_text("confirm")),
        ],
    )
    .unwrap_or_else(|error| panic!("{type_name}.screens: {error}"));
    let log = match host.get_property(world, entity, type_name, "log") {
        Some(PropertyValue::String(log)) => log,
        other => panic!("{type_name}.log: {other:?}"),
    };
    let commands = &world.resource::<UiCanvas>().unwrap().commands;
    let draws = hash(&format!("{commands:?}"));
    assert_eq!(
        log,
        SCREENS_LOG,
        "{type_name}: the log:\n{}",
        log.replace(';', "\n")
    );
    assert_eq!(
        draws,
        SCREENS_DRAWS,
        "{type_name}: {} draws hash to {draws:#x}",
        commands.len()
    );
}
