//! The on-screen controls an input map declares (Phase 100A15), placed and drawn by the engine.
//!
//! When the game starts, the map's `touch_controls` become the [`Input`]'s controls
//! ([`install`]). Each frame, before the fingers are read, they are placed inside the device's
//! safe area at the frame's UI scale ([`lay_out`]), so turning the phone or changing the UI
//! scale moves them. After gameplay has drawn, they are drawn over it while the player is
//! playing by touch ([`touch_controls_system`]): a ring with a knob for each stick, a disc with
//! its label for each button.

use ackee_core::math::Vec2;
use ackee_ecs::World;
use ackee_platform::device::Device;
use ackee_platform::onscreen::{PlayerControls, TouchControls};
use ackee_platform::{Input, InputMap};
use ackee_scene::PlayerSettings;
use ackee_scene::ui::{TextAlign, UI_HEIGHT, UiCanvas};

/// Whether this is a phone or a tablet, where the controls show from the start.
const TOUCH_DEVICE: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// Whether to show a touch player's controls from the start: on a phone or a tablet, unless
/// `ACKEE_TOUCH_DEVICE` says (a desktop's frame compared with a phone's).
fn touch_device() -> bool {
    use ackee_core::cvar::Switch;
    match ackee_core::cvar::switch("platform.touch_device") {
        Switch::On => true,
        Switch::Off => false,
        Switch::Auto => TOUCH_DEVICE,
    }
}

/// Puts the map's declared controls in force, or takes away any it does not declare.
pub fn install(world: &mut World) {
    let layout = world
        .resource::<InputMap>()
        .map(|map| map.touch_controls.clone())
        .filter(|layout| !layout.is_empty());
    let Some(input) = world.resource_mut::<Input>() else {
        return;
    };
    match layout {
        Some(layout) => input.set_touch_controls(Some(TouchControls::from_layout(layout))),
        None if input
            .touch_controls()
            .is_some_and(|controls| controls.layout.is_some()) =>
        {
            input.set_touch_controls(None);
        }
        None => {}
    }
}

/// The window's size in pixels and the pixels in a UI unit at the UI scale in force.
fn screen(world: &World) -> Option<(Vec2, f32)> {
    let window = world.resource::<Input>()?.window_size()?;
    let scale = world.resource::<UiCanvas>().map_or(1.0, UiCanvas::scale);
    Some((window, window.y.max(1.0) * scale / UI_HEIGHT))
}

/// Places the declared controls in the safe area; the engine calls it each frame before the
/// fingers are read.
pub fn lay_out(world: &mut World) {
    sync_player_controls(world);
    let Some((window, unit)) = screen(world) else {
        return;
    };
    let safe_area = world
        .resource::<Device>()
        .map_or([0.0; 4], |device| device.safe_area);
    if let Some(input) = world.resource_mut::<Input>() {
        input.lay_out_touch_controls(window, safe_area, unit);
    }
}

/// Keeps what the player changed of the controls (Phase 100A15) and their settings together:
/// a control the player dragged last frame is written to `touch.<kind><n>.x` and `.y`, and
/// otherwise the settings, which an options screen may have changed, are read into the
/// controls. See [`PlayerControls`].
fn sync_player_controls(world: &mut World) {
    let moved = world
        .resource_mut::<Input>()
        .and_then(Input::touch_controls_mut)
        .filter(|controls| controls.layout.is_some())
        .and_then(|controls| {
            controls
                .take_moved()
                .then(|| controls.player.offset_settings())
        });
    if let Some(offsets) = moved {
        if let Some(settings) = world.resource_mut::<PlayerSettings>() {
            for (name, value) in offsets {
                if settings.values.get(&name) != Some(&value) {
                    settings.values.insert(name, value);
                    settings.dirty = true;
                }
            }
        }
        return;
    }
    let values = world
        .resource::<PlayerSettings>()
        .map(|settings| &settings.values);
    let Some(counts) = world
        .resource::<Input>()
        .and_then(Input::touch_controls)
        .and_then(|controls| controls.layout.as_ref())
        .map(|layout| (layout.sticks.len(), layout.buttons.len()))
    else {
        return;
    };
    let player = PlayerControls::from_settings(
        |name| values.and_then(|values| values.get(name).copied()),
        counts.0,
        counts.1,
    );
    if let Some(controls) = world
        .resource_mut::<Input>()
        .and_then(Input::touch_controls_mut)
        && controls.player != player
    {
        controls.player = player;
    }
}

/// Draws the declared controls over what gameplay drew, while they are showing.
pub fn touch_controls_system(world: &mut World) {
    let Some((_, unit)) = screen(world) else {
        return;
    };
    let Some(input) = world.resource::<Input>() else {
        return;
    };
    let Some(controls) = input.touch_controls() else {
        return;
    };
    let Some(layout) = &controls.layout else {
        return;
    };
    if !controls.visible(input.last_device(), touch_device()) {
        return;
    }
    // While the player arranges them, the controls are drawn fully, so each can be seen.
    let opacity = if controls.arranging() {
        1.0
    } else {
        controls.opacity()
    };
    let white = |alpha: f32| [1.0, 1.0, 1.0, alpha * opacity];
    let mut shapes = Vec::new();
    for (stick, _) in &controls.sticks {
        let centre = stick.centre() / unit;
        let radius = stick.radius / unit;
        shapes.push(Shape::disc(centre, radius, white(0.12), white(0.55)));
        let knob = centre + stick.value() * radius;
        let alpha = if stick.held() { 0.75 } else { 0.45 };
        shapes.push(Shape::disc(knob, radius * 0.42, white(alpha), white(0.0)));
    }
    for ((button, _), desc) in controls.buttons.iter().zip(&layout.buttons) {
        let [x, y, width, height] = button.area.map(|v| v / unit);
        let centre = Vec2::new(x + width * 0.5, y + height * 0.5);
        let radius = width.min(height) * 0.5;
        let fill = if button.down() { 0.45 } else { 0.15 };
        shapes.push(Shape::disc(centre, radius, white(fill), white(0.6)));
        if !desc.label.is_empty() {
            shapes.push(Shape::Label {
                centre,
                size: radius * 0.5,
                color: white(0.9),
                text: desc.label.clone(),
            });
        }
    }
    let Some(canvas) = world.resource_mut::<UiCanvas>() else {
        return;
    };
    canvas.set_clip(None);
    for shape in shapes {
        shape.draw(canvas);
    }
}

/// One thing the controls draw, in UI units.
enum Shape {
    Disc {
        centre: Vec2,
        radius: f32,
        fill: [f32; 4],
        ring: [f32; 4],
    },
    Label {
        centre: Vec2,
        size: f32,
        color: [f32; 4],
        text: String,
    },
}

impl Shape {
    fn disc(centre: Vec2, radius: f32, fill: [f32; 4], ring: [f32; 4]) -> Self {
        Self::Disc {
            centre,
            radius,
            fill,
            ring,
        }
    }

    fn draw(self, canvas: &mut UiCanvas) {
        match self {
            Self::Disc {
                centre,
                radius,
                fill,
                ring,
            } => {
                let rect = [
                    centre.x - radius,
                    centre.y - radius,
                    radius * 2.0,
                    radius * 2.0,
                ];
                canvas.rounded_rect(rect, radius, fill);
                if ring[3] > 0.0 {
                    canvas.border(rect, (radius * 0.04).max(2.0), radius, ring);
                }
            }
            Self::Label {
                centre,
                size,
                color,
                text,
            } => {
                // A line is placed by its top; its middle sits about half a size below.
                canvas.text(
                    [centre.x, centre.y - size * 0.55],
                    size,
                    color,
                    TextAlign::Center,
                    text,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::touch::TouchPhase;

    const MAP: &str = r#"(
        actions: { "Jump": [Key(Space), PadButton(South)] },
        axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]) },
        touch_controls: (
            show: Always,
            sticks: [(stick: Left, place: (anchor: BottomLeft, offset: (40.0, 40.0), size: (300.0, 300.0)))],
            buttons: [(button: South, place: (anchor: BottomRight, offset: (60.0, 50.0), size: (150.0, 150.0)), label: "JUMP")],
        ),
    )"#;

    fn world() -> World {
        let mut world = World::new();
        let mut input = Input::default();
        input.set_window_size(Vec2::new(2560.0, 1440.0));
        world.insert_resource(input);
        world.insert_resource(ron::from_str::<InputMap>(MAP).unwrap());
        world.insert_resource(UiCanvas::default());
        world.insert_resource(Device {
            safe_area: [100.0, 0.0, 100.0, 40.0],
            ..Device::default()
        });
        install(&mut world);
        world
    }

    #[test]
    fn the_maps_controls_are_placed_in_the_safe_area_and_drive_its_actions() {
        let mut world = world();
        lay_out(&mut world);
        let input = world.resource_mut::<Input>().unwrap();
        let controls = input.touch_controls().unwrap();
        // Two pixels a UI unit: the stick starts 100 + 80 pixels in, its bottom 40 + 80 up.
        assert_eq!(controls.sticks[0].0.area, [180.0, 720.0, 600.0, 600.0]);
        let button = controls.buttons[0].0.area;
        assert_eq!(
            button,
            [2560.0 - 100.0 - 420.0, 1440.0 - 40.0 - 400.0, 300.0, 300.0]
        );
        input.touch_event(1, TouchPhase::Started, Vec2::new(2260.0, 1150.0), None);
        input.advance_touch(1.0 / 60.0);
        let map = world.resource::<InputMap>().unwrap();
        assert!(map.action_down(world.resource::<Input>().unwrap(), "Jump"));
    }

    #[test]
    fn the_controls_are_drawn_over_the_game() {
        let mut world = world();
        lay_out(&mut world);
        touch_controls_system(&mut world);
        let canvas = world.resource::<UiCanvas>().unwrap();
        // The stick's ring and knob, the button's disc and its label.
        assert_eq!(canvas.commands.len(), 1 + 2 + 1 + 2 + 1);
        assert!(canvas.commands.iter().any(|command| matches!(
            command,
            ackee_scene::ui::UiCommand::Text { text, .. } if text == "JUMP"
        )));
    }

    #[test]
    fn a_map_without_controls_takes_the_declared_ones_away() {
        let mut world = world();
        world.insert_resource(InputMap::default());
        install(&mut world);
        assert!(
            world
                .resource::<Input>()
                .unwrap()
                .touch_controls()
                .is_none()
        );
    }
}
